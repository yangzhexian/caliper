use crate::gpu_context::{
    GpuContext, TimestampQueryHelper, get_or_init_gpu_context, gpu_runtime_error_measurement,
    unavailable_gpu_measurement,
};
use crate::gpu_shaders::{
    FP16_GEMM_EMULATED_WGSL, FP16_GEMM_NATIVE_WGSL, FP32_COMPUTE_WGSL, FRAME_PARTICLE_WGSL,
    FRAME_SHADE_WGSL, Fp32Params, FrameParams, GemmParams, VRAM_BANDWIDTH_WGSL, VramParams,
    compute_frame_pacing_stats, expected_fp32_workgroup_sum, pack2x16float_host,
};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, SeriesPoint, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;
use wgpu::util::DeviceExt;

pub(crate) const FP32_ALPHA: f32 = -1023.0 / 1024.0;
pub(crate) const FP32_BETA: f32 = 2047.0 / 1024.0;
const FP32_REL_ERR_LIMIT: f64 = 1e-5;
const FP16_GEMM_REL_ERR_LIMIT: f64 = 1e-4;
const VRAM_EXPECTED_TRIAD: f32 = 9.0;
const VRAM_ABS_ERR_LIMIT: f32 = 1e-5;
const FRAME_SIM_ERR_LIMIT: f32 = 1e-3;
const PCIE_SEED: u32 = 0x5A17_C3E9;

const GEMM_PALETTE: [f32; 8] = [-0.75, -0.5, -0.25, 0.25, 0.5, 0.75, -0.5, 0.25];

/// High arithmetic intensity FP32 FMA GPU compute benchmark.
pub struct GpuFp32ComputeWorkload;

impl Workload for GpuFp32ComputeWorkload {
    fn id(&self) -> &'static str {
        "gpu.fp32_compute.v1"
    }

    fn display_name(&self) -> &'static str {
        "GPU FP32 Shader Compute (FMA)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Gflops
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_with_gpu(config, "fp32_compute", |ctx| run_fp32_compute(ctx, config))
    }
}

/// Shared-memory tiled FP16 GEMM benchmark simulating AI prefill compute throughput.
pub struct GpuFp16GemmWorkload;

impl Workload for GpuFp16GemmWorkload {
    fn id(&self) -> &'static str {
        "gpu.fp16_gemm.v1"
    }

    fn display_name(&self) -> &'static str {
        "GPU FP16 Tiled GEMM (AI Prefill)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Gflops
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_with_gpu(config, "fp16_gemm", |ctx| run_fp16_gemm(ctx, config))
    }
}

/// Large-buffer VRAM Copy and STREAM Triad (`a = b + q * c`) sustained memory bandwidth test.
pub struct GpuVramBandwidthWorkload;

impl Workload for GpuVramBandwidthWorkload {
    fn id(&self) -> &'static str {
        "gpu.vram_bandwidth.v1"
    }

    fn display_name(&self) -> &'static str {
        "GPU VRAM Bandwidth (Copy & Triad)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::GbPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_with_gpu(config, "vram_bandwidth", |ctx| {
            run_vram_bandwidth(ctx, config)
        })
    }
}

/// Bidirectional Host <-> Device PCIe transfer bandwidth benchmark (H2D & D2H).
pub struct GpuPcieTransferWorkload;

impl Workload for GpuPcieTransferWorkload {
    fn id(&self) -> &'static str {
        "gpu.pcie_transfer.v1"
    }

    fn display_name(&self) -> &'static str {
        "GPU PCIe Transfer Bandwidth (H2D/D2H)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::GbPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_with_gpu(config, "pcie_transfer", |ctx| {
            run_pcie_transfer(ctx, config)
        })
    }
}

/// Multi-frame GPU compute rendering simulation reporting Avg FPS, 1%/0.1% Low, and frame-time percentiles.
pub struct GpuFramePacingSimWorkload;

impl Workload for GpuFramePacingSimWorkload {
    fn id(&self) -> &'static str {
        "gpu.frame_pacing_sim.v1"
    }

    fn display_name(&self) -> &'static str {
        "GPU Frame Pacing Simulation (Multi-Frame)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Fps
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_with_gpu(config, "frame_pacing_sim", |ctx| {
            run_frame_pacing_sim(ctx, config)
        })
    }
}

fn warmup_config(config: &RunConfig) -> RunConfig {
    RunConfig {
        quick: true,
        ..config.clone()
    }
}

fn run_with_gpu(
    config: &RunConfig,
    context: &str,
    run: impl FnOnce(&GpuContext) -> Result<IterationMeasurement, String>,
) -> IterationMeasurement {
    let ctx = match get_or_init_gpu_context(config.gpu_adapter_filter.as_deref()) {
        Ok(ctx) => ctx,
        Err(reason) => return unavailable_gpu_measurement(&reason),
    };
    match run(&ctx) {
        Ok(measurement) => measurement,
        Err(err) => gpu_runtime_error_measurement(&ctx, context, &err),
    }
}

pub(crate) fn create_simple_compute_pipeline(
    ctx: &GpuContext,
    label: &str,
    wgsl: &str,
    entry_point: &str,
) -> wgpu::ComputePipeline {
    let shader = ctx
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(wgsl.into()),
        });
    ctx.device
        .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: None,
            module: &shader,
            entry_point: Some(entry_point),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        })
}

fn run_fp32_compute(ctx: &GpuContext, config: &RunConfig) -> Result<IterationMeasurement, String> {
    let (wg_x, wg_y, rounds, dispatches) = if config.quick {
        (64_u32, 16_u32, 128_u32, 1_u32)
    } else {
        (256_u32, 64_u32, 512_u32, 6_u32)
    };
    let num_wgs = (wg_x as usize) * (wg_y as usize);

    let params = Fp32Params {
        alpha: FP32_ALPHA,
        beta: FP32_BETA,
        rounds,
        wg_x,
    };
    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fp32-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let out_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fp32-wg-out"),
        size: (num_wgs * std::mem::size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let pipeline = create_simple_compute_pipeline(ctx, "fp32-compute", FP32_COMPUTE_WGSL, "main");
    let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fp32-bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: out_buf.as_entire_binding(),
            },
        ],
    });

    let ts = TimestampQueryHelper::new(ctx, "fp32-ts");
    let mut total_secs = 0.0_f64;
    let mut all_used_ts = ts.is_some();

    for _ in 0..dispatches {
        let (secs, used_ts) = ctx.time_compute_pass("fp32-pass", ts.as_ref(), |pass| {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        })?;
        total_secs += secs;
        all_used_ts &= used_ts;
    }

    let readback = ctx.read_buffer_f32(&out_buf, 0, num_wgs)?;
    let (max_rel_err, ok) = verify_fp32_outputs(&readback, FP32_ALPHA, rounds);

    // 256 threads/wg * 256 FLOPs/round * rounds * num_wgs * dispatches.
    let total_flops = (num_wgs as f64) * 256.0 * 256.0 * f64::from(rounds) * f64::from(dispatches);
    let gflops = (total_flops / total_secs.max(1e-9)) / 1e9;
    black_box(readback[0]);

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("tflops".into(), gflops / 1000.0);
    extra_metrics.insert("residual_rel_err".into(), max_rel_err);

    Ok(IterationMeasurement {
        value: gflops,
        checksum: Some(format!(
            "wg0={:.4}, max_rel_err={:.2e}",
            readback[0], max_rel_err
        )),
        verification_ok: ok,
        expected_checksum: Some(format!("max_rel_err<{FP32_REL_ERR_LIMIT:.0e}")),
        series_points: Vec::new(),
        attributes: ctx.base_attributes(all_used_ts),
        extra_metrics,
    })
}

pub(crate) fn verify_fp32_outputs(outputs: &[f32], alpha: f32, rounds: u32) -> (f64, bool) {
    if outputs.is_empty() {
        return (f64::INFINITY, false);
    }
    let expected_by_mod: [f64; 8] =
        std::array::from_fn(|m| expected_fp32_workgroup_sum(alpha, rounds, m as u32));

    let mut max_rel_err = 0.0_f64;
    let mut all_finite = true;
    for (wg_id, &val) in outputs.iter().enumerate() {
        if !val.is_finite() {
            all_finite = false;
            max_rel_err = f64::INFINITY;
            break;
        }
        let exp = expected_by_mod[wg_id & 7];
        let rel = (f64::from(val) - exp).abs() / exp.abs().max(1.0);
        if rel > max_rel_err {
            max_rel_err = rel;
        }
    }
    let ok = all_finite && max_rel_err < FP32_REL_ERR_LIMIT;
    (max_rel_err, ok)
}

#[inline]
fn gemm_a_val(row: usize, col: usize) -> f32 {
    let idx = (row.wrapping_mul(13) ^ col.wrapping_mul(7) ^ (row >> 3)) & 7;
    GEMM_PALETTE[idx]
}

#[inline]
fn gemm_b_val(row: usize, col: usize) -> f32 {
    let idx = (row.wrapping_mul(11) ^ col.wrapping_mul(17) ^ (col >> 2)) & 7;
    GEMM_PALETTE[idx]
}

fn build_packed_gemm_matrices(n: usize) -> (Vec<u32>, Vec<u32>) {
    let words = (n * n) / 2;
    let mut a_packed = Vec::with_capacity(words);
    let mut b_packed = Vec::with_capacity(words);
    for r in 0..n {
        let mut c = 0;
        while c < n {
            a_packed.push(pack2x16float_host(gemm_a_val(r, c), gemm_a_val(r, c + 1)));
            b_packed.push(pack2x16float_host(gemm_b_val(r, c), gemm_b_val(r, c + 1)));
            c += 2;
        }
    }
    (a_packed, b_packed)
}

fn run_fp16_gemm(ctx: &GpuContext, config: &RunConfig) -> Result<IterationMeasurement, String> {
    let max_binding = ctx
        .limits
        .max_storage_buffer_binding_size
        .min(ctx.limits.max_buffer_size);
    let (n, repeats) = if config.quick {
        (512_usize, 2_u32)
    } else if max_binding >= 64 * 1024 * 1024 {
        (4096_usize, 8_u32)
    } else {
        (2048_usize, 16_u32)
    };

    let (a_packed, b_packed) = build_packed_gemm_matrices(n);
    let params = GemmParams {
        n: n as u32,
        _pad1: 0,
        _pad2: 0,
        _pad3: 0,
    };

    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fp16-gemm-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let a_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fp16-gemm-a"),
            contents: bytemuck::cast_slice(&a_packed),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let b_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fp16-gemm-b"),
            contents: bytemuck::cast_slice(&b_packed),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let c_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fp16-gemm-c"),
        size: (n * n * std::mem::size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let (wgsl, fp16_mode) = if ctx.supports_shader_f16 {
        (FP16_GEMM_NATIVE_WGSL, "native_f16")
    } else {
        (FP16_GEMM_EMULATED_WGSL, "emulated_f16x2")
    };
    let pipeline = create_simple_compute_pipeline(ctx, "fp16-gemm", wgsl, "main");
    let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fp16-gemm-bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: a_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: b_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: c_buf.as_entire_binding(),
            },
        ],
    });

    let grid = (n / 64) as u32;
    let ts = TimestampQueryHelper::new(ctx, "fp16-gemm-ts");
    let mut total_secs = 0.0_f64;
    let mut all_used_ts = ts.is_some();

    for _ in 0..repeats {
        let (secs, used_ts) = ctx.time_compute_pass("fp16-gemm-pass", ts.as_ref(), |pass| {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(grid, grid, 1);
        })?;
        total_secs += secs;
        all_used_ts &= used_ts;
    }

    let c_host = ctx.read_buffer_f32(&c_buf, 0, n * n)?;
    let check = verify_fp16_gemm_result(n, &c_host);
    black_box(c_host[0]);

    let flops = 2.0 * (n as f64).powi(3) * f64::from(repeats);
    let gflops = (flops / total_secs.max(1e-9)) / 1e9;

    let mut attributes = ctx.base_attributes(all_used_ts);
    attributes.insert("gpu_fp16_mode".into(), fp16_mode.into());
    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("tflops".into(), gflops / 1000.0);
    extra_metrics.insert("residual_rel_err".into(), check.residual_rel_err);

    Ok(IterationMeasurement {
        value: gflops,
        checksum: Some(format!(
            "wsum={:.4} (rel_err={:.2e}, mode={fp16_mode})",
            check.actual_wsum, check.residual_rel_err
        )),
        verification_ok: check.passed,
        expected_checksum: Some(format!(
            "wsum={:.4} (rel_err<{FP16_GEMM_REL_ERR_LIMIT:.0e})",
            check.expected_wsum
        )),
        series_points: Vec::new(),
        attributes,
        extra_metrics,
    })
}

pub(crate) struct GemmVerifySummary {
    pub expected_wsum: f64,
    pub actual_wsum: f64,
    pub residual_rel_err: f64,
    pub passed: bool,
}

pub(crate) fn verify_fp16_gemm_result(n: usize, c_host: &[f32]) -> GemmVerifySummary {
    if c_host.len() != n * n || n == 0 {
        return GemmVerifySummary {
            expected_wsum: 0.0,
            actual_wsum: 0.0,
            residual_rel_err: f64::INFINITY,
            passed: false,
        };
    }

    // 1. Direct spot-check on 16 deterministic coordinates.
    let mut max_rel_err = 0.0_f64;
    for s in 0..16_usize {
        let row = (s.wrapping_mul(131) + 17) % n;
        let col = (s.wrapping_mul(257) + 31) % n;
        let actual = c_host[row * n + col];
        if !actual.is_finite() {
            return GemmVerifySummary {
                expected_wsum: 0.0,
                actual_wsum: f64::NAN,
                residual_rel_err: f64::INFINITY,
                passed: false,
            };
        }
        let mut expected = 0.0_f64;
        for k in 0..n {
            expected += f64::from(gemm_a_val(row, k)) * f64::from(gemm_b_val(k, col));
        }
        let rel = (f64::from(actual) - expected).abs() / expected.abs().max(1.0);
        if rel > max_rel_err {
            max_rel_err = rel;
        }
    }

    // 2. Freivalds-style bilinear weighted sum u^T C v == (u^T A) (B v), touching every element of C.
    let u: Vec<f64> = (0..n).map(|i| 1.0 + ((i % 7) as f64) * 0.25).collect();
    let v: Vec<f64> = (0..n).map(|j| 0.75 + ((j % 5) as f64) * 0.25).collect();

    let mut ua = vec![0.0_f64; n];
    let mut bv = vec![0.0_f64; n];
    for r in 0..n {
        let ur = u[r];
        let mut bv_acc = 0.0_f64;
        for c in 0..n {
            ua[c] += ur * f64::from(gemm_a_val(r, c));
            bv_acc += f64::from(gemm_b_val(r, c)) * v[c];
        }
        bv[r] = bv_acc;
    }
    let expected_wsum: f64 = ua.iter().zip(bv.iter()).map(|(x, y)| x * y).sum();

    let mut actual_wsum = 0.0_f64;
    for r in 0..n {
        let row_slice = &c_host[r * n..(r + 1) * n];
        let mut row_dot = 0.0_f64;
        for (c, &val) in row_slice.iter().enumerate() {
            if !val.is_finite() {
                return GemmVerifySummary {
                    expected_wsum,
                    actual_wsum: f64::NAN,
                    residual_rel_err: f64::INFINITY,
                    passed: false,
                };
            }
            row_dot += f64::from(val) * v[c];
        }
        actual_wsum += u[r] * row_dot;
    }

    let wsum_rel_err = (actual_wsum - expected_wsum).abs() / expected_wsum.abs().max(1.0);
    let residual_rel_err = max_rel_err.max(wsum_rel_err);
    let passed = residual_rel_err.is_finite() && residual_rel_err < FP16_GEMM_REL_ERR_LIMIT;

    GemmVerifySummary {
        expected_wsum,
        actual_wsum,
        residual_rel_err,
        passed,
    }
}

fn clamp_vram_array_bytes(ctx: &GpuContext, quick: bool) -> u64 {
    let target: u64 = if quick {
        32 * 1024 * 1024
    } else {
        192 * 1024 * 1024
    };
    let max_allowed = ctx
        .limits
        .max_buffer_size
        .min(ctx.limits.max_storage_buffer_binding_size);
    // Align to 4096 bytes (256 vec4<f32> workgroup stride).
    let clamped = target.min(max_allowed) & !4095_u64;
    clamped.max(4 * 1024 * 1024).min(max_allowed & !4095_u64)
}

fn dispatch_grid_2d(total_workgroups: u32, max_per_dim: u32) -> (u32, u32) {
    let cap = max_per_dim.max(1);
    if total_workgroups <= cap {
        (total_workgroups.max(1), 1)
    } else {
        let wg_x = cap.min(4096);
        let wg_y = total_workgroups.div_ceil(wg_x);
        (wg_x, wg_y)
    }
}

fn run_vram_bandwidth(
    ctx: &GpuContext,
    config: &RunConfig,
) -> Result<IterationMeasurement, String> {
    let array_bytes = clamp_vram_array_bytes(ctx, config.quick);
    let len_vec4 = (array_bytes / 16) as u32;
    let total_wgs = len_vec4.div_ceil(256);
    let (wg_x, wg_y) = dispatch_grid_2d(total_wgs, ctx.limits.max_compute_workgroups_per_dimension);

    let params = VramParams {
        len_vec4,
        wg_x,
        scalar: 3.0,
        _pad: 0,
    };
    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vram-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });

    let make_storage = |label: &str, extra: wgpu::BufferUsages| {
        ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: array_bytes,
            usage: wgpu::BufferUsages::STORAGE | extra,
            mapped_at_creation: false,
        })
    };
    let buf_a = make_storage("vram-a", wgpu::BufferUsages::COPY_SRC);
    let buf_b = make_storage("vram-b", wgpu::BufferUsages::empty());
    let buf_c = make_storage("vram-c", wgpu::BufferUsages::empty());

    let shader = ctx
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vram-bandwidth-shader"),
            source: wgpu::ShaderSource::Wgsl(VRAM_BANDWIDTH_WGSL.into()),
        });
    let bgl = ctx
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vram-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage_rw_entry(1),
                storage_rw_entry(2),
                storage_rw_entry(3),
            ],
        });
    let pl = ctx
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vram-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
    let make_pipe = |entry: &str| {
        ctx.device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
    };
    let init_pipe = make_pipe("init_arrays");
    let copy_pipe = make_pipe("copy_kernel");
    let triad_pipe = make_pipe("triad_kernel");

    let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("vram-bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: buf_a.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: buf_b.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: buf_c.as_entire_binding(),
            },
        ],
    });

    // Initialize b = 1.5, c = 2.5, a = 0.0 on GPU.
    let _ = ctx.time_compute_pass("vram-init", None, |pass| {
        pass.set_pipeline(&init_pipe);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(wg_x, wg_y, 1);
    })?;

    let (chunks, dispatches_per_chunk) = if config.quick {
        (1_u32, 4_u32)
    } else {
        (6_u32, 4_u32)
    };
    let total_passes = f64::from(chunks * dispatches_per_chunk);
    let ts = TimestampQueryHelper::new(ctx, "vram-ts");

    let mut copy_secs = 0.0_f64;
    let mut triad_secs = 0.0_f64;
    let mut all_used_ts = ts.is_some();

    for _ in 0..chunks {
        let (s, used) = ctx.time_compute_pass("vram-copy", ts.as_ref(), |pass| {
            pass.set_pipeline(&copy_pipe);
            pass.set_bind_group(0, &bind_group, &[]);
            for _ in 0..dispatches_per_chunk {
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            }
        })?;
        copy_secs += s;
        all_used_ts &= used;
    }

    for _ in 0..chunks {
        let (s, used) = ctx.time_compute_pass("vram-triad", ts.as_ref(), |pass| {
            pass.set_pipeline(&triad_pipe);
            pass.set_bind_group(0, &bind_group, &[]);
            for _ in 0..dispatches_per_chunk {
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            }
        })?;
        triad_secs += s;
        all_used_ts &= used;
    }

    // Readback spot-check head, middle, and tail of buffer A (1024 floats each) for a[i] == 9.0.
    let sample_floats = 1024_usize;
    let sample_bytes = (sample_floats * std::mem::size_of::<f32>()) as u64;
    let mid_off = ((array_bytes / 2) & !255_u64).min(array_bytes.saturating_sub(sample_bytes));
    let tail_off = array_bytes.saturating_sub(sample_bytes);

    let head = ctx.read_buffer_f32(&buf_a, 0, sample_floats)?;
    let mid = ctx.read_buffer_f32(&buf_a, mid_off, sample_floats)?;
    let tail = ctx.read_buffer_f32(&buf_a, tail_off, sample_floats)?;

    let (max_err, ok) = verify_vram_triad_samples(&[&head, &mid, &tail]);
    black_box(mid[0]);

    let copy_gb_s = (2.0 * (array_bytes as f64) * total_passes) / copy_secs.max(1e-9) / 1e9;
    let triad_gb_s = (3.0 * (array_bytes as f64) * total_passes) / triad_secs.max(1e-9) / 1e9;
    let buffer_mib = (array_bytes as f64) / (1024.0 * 1024.0);

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("copy_gb_s".into(), copy_gb_s);
    extra_metrics.insert("triad_gb_s".into(), triad_gb_s);
    extra_metrics.insert("buffer_mib".into(), buffer_mib);

    Ok(IterationMeasurement {
        value: triad_gb_s,
        checksum: Some(format!("a[mid]={:.2}, max_err={max_err:.2e}", mid[0])),
        verification_ok: ok,
        expected_checksum: Some("a[i]=9.00".into()),
        series_points: Vec::new(),
        attributes: ctx.base_attributes(all_used_ts),
        extra_metrics,
    })
}

fn storage_rw_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) fn verify_vram_triad_samples(slices: &[&[f32]]) -> (f32, bool) {
    let mut max_err = 0.0_f32;
    let mut seen_any = false;
    for slice in slices {
        for &v in *slice {
            seen_any = true;
            if !v.is_finite() {
                return (f32::INFINITY, false);
            }
            let err = (v - VRAM_EXPECTED_TRIAD).abs();
            if err > max_err {
                max_err = err;
            }
        }
    }
    (max_err, seen_any && max_err < VRAM_ABS_ERR_LIMIT)
}

#[inline]
fn pcie_expected_word(word_idx: usize, seed: u32) -> u32 {
    let mut x = (word_idx as u32).wrapping_mul(0x9E37_79B1) ^ seed;
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x.wrapping_mul(0xC2B2_AE35) ^ (x >> 16)
}

fn fill_pcie_region_words(start_word: usize, count: usize, seed: u32) -> Vec<u32> {
    (0..count)
        .map(|i| pcie_expected_word(start_word + i, seed))
        .collect()
}

fn run_pcie_transfer(ctx: &GpuContext, config: &RunConfig) -> Result<IterationMeasurement, String> {
    let target_bytes: u64 = if config.quick {
        16 * 1024 * 1024
    } else {
        128 * 1024 * 1024
    };
    let transfer_bytes = target_bytes
        .min(ctx.limits.max_buffer_size)
        .max(4 * 1024 * 1024)
        & !4095_u64;
    let rounds: usize = if config.quick { 2 } else { 8 };

    let upload_staging = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pcie-upload-staging"),
        size: transfer_bytes,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let device_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pcie-device-vram"),
        size: transfer_bytes,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let download_staging = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pcie-download-staging"),
        size: transfer_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let check_bytes: usize = 4096;
    let check_words = check_bytes / 4;
    let total_bytes_usize = transfer_bytes as usize;
    let mid_byte_off = (total_bytes_usize / 2) & !4095;
    let tail_byte_off = total_bytes_usize - check_bytes;

    let head_words = fill_pcie_region_words(0, check_words, PCIE_SEED);
    let mid_words = fill_pcie_region_words(mid_byte_off / 4, check_words, PCIE_SEED);
    let tail_words = fill_pcie_region_words(tail_byte_off / 4, check_words, PCIE_SEED);

    // Pre-build incompressible host source buffer outside the timed window.
    let mut host_src = vec![0_u8; total_bytes_usize];
    {
        let host_words: &mut [u32] = bytemuck::cast_slice_mut(&mut host_src);
        let mut state: u32 = PCIE_SEED ^ 0x9E37_79B9;
        for w in host_words.iter_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *w = state;
        }
        host_words[0..check_words].copy_from_slice(&head_words);
        host_words[mid_byte_off / 4..mid_byte_off / 4 + check_words].copy_from_slice(&mid_words);
        host_words[tail_byte_off / 4..tail_byte_off / 4 + check_words].copy_from_slice(&tail_words);
    }

    // Host -> Device transfer: stream from host RAM into MAP_WRITE staging then copy to VRAM
    // each round so WDDM / ReBAR cannot keep a static upload buffer resident in VRAM across rounds.
    let mut h2d_secs = 0.0_f64;
    for _ in 0..rounds {
        let t0 = Instant::now();
        ctx.map_buffer_write(&upload_staging, |view| {
            view.copy_from_slice(&host_src);
        })?;
        let mut enc = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pcie-h2d-enc"),
            });
        enc.copy_buffer_to_buffer(&upload_staging, 0, &device_buf, 0, transfer_bytes);
        ctx.queue.submit(Some(enc.finish()));
        ctx.poll_wait()?;
        h2d_secs += t0.elapsed().as_secs_f64().max(1e-9);
    }

    // Device -> Host transfer: submit & wait per round symmetrically.
    let mut d2h_secs = 0.0_f64;
    for _ in 0..rounds {
        let mut enc = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pcie-d2h-enc"),
            });
        enc.copy_buffer_to_buffer(&device_buf, 0, &download_staging, 0, transfer_bytes);
        let cmd = enc.finish();
        let t0 = Instant::now();
        ctx.queue.submit(Some(cmd));
        ctx.poll_wait()?;
        d2h_secs += t0.elapsed().as_secs_f64().max(1e-9);
    }

    // Map download_staging and verify head, mid, and tail bit-for-bit.
    let (ok, mismatches) = verify_pcie_download_buffer(
        ctx,
        &download_staging,
        mid_byte_off,
        tail_byte_off,
        &head_words,
        &mid_words,
        &tail_words,
    )?;

    let total_transfer_bytes = (transfer_bytes as f64) * (rounds as f64);
    let h2d_gb_s = total_transfer_bytes / h2d_secs / 1e9;
    let d2h_gb_s = total_transfer_bytes / d2h_secs / 1e9;
    let avg_gb_s = 0.5 * (h2d_gb_s + d2h_gb_s);
    let transfer_mib = (transfer_bytes as f64) / (1024.0 * 1024.0);

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("h2d_gb_s".into(), h2d_gb_s);
    extra_metrics.insert("d2h_gb_s".into(), d2h_gb_s);
    extra_metrics.insert("transfer_mib".into(), transfer_mib);

    Ok(IterationMeasurement {
        value: avg_gb_s,
        checksum: Some(format!("head/mid/tail verified (mismatches={mismatches})")),
        verification_ok: ok,
        expected_checksum: Some("mismatches=0".into()),
        series_points: Vec::new(),
        attributes: ctx.base_attributes(false),
        extra_metrics,
    })
}

fn verify_pcie_download_buffer(
    ctx: &GpuContext,
    download_staging: &wgpu::Buffer,
    mid_byte_off: usize,
    tail_byte_off: usize,
    head_expected: &[u32],
    mid_expected: &[u32],
    tail_expected: &[u32],
) -> Result<(bool, usize), String> {
    let slice = download_staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    ctx.poll_wait()?;
    rx.recv()
        .map_err(|e| format!("pcie map channel closed: {e}"))?
        .map_err(|e| format!("pcie map read failed: {e}"))?;

    let view = slice
        .get_mapped_range()
        .map_err(|e| format!("pcie get_mapped_range failed: {e}"))?;
    let bytes: &[u8] = &view;
    let check_bytes = head_expected.len() * 4;

    let head_actual = bytemuck::cast_slice::<u8, u32>(&bytes[0..check_bytes]);
    let mid_actual =
        bytemuck::cast_slice::<u8, u32>(&bytes[mid_byte_off..mid_byte_off + check_bytes]);
    let tail_actual =
        bytemuck::cast_slice::<u8, u32>(&bytes[tail_byte_off..tail_byte_off + check_bytes]);

    let mismatches = count_word_mismatches(head_actual, head_expected)
        + count_word_mismatches(mid_actual, mid_expected)
        + count_word_mismatches(tail_actual, tail_expected);
    black_box(head_actual[0]);

    drop(view);
    download_staging.unmap();
    Ok((mismatches == 0, mismatches))
}

fn count_word_mismatches(actual: &[u32], expected: &[u32]) -> usize {
    actual
        .iter()
        .zip(expected.iter())
        .filter(|(a, b)| a != b)
        .count()
}

fn init_particles(count: usize) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
    let mut pos = Vec::with_capacity(count);
    let mut vel = Vec::with_capacity(count);
    for i in 0..count {
        let f = (i as f32) * 0.618_034;
        let radius = 0.35 + ((i & 63) as f32) * 0.015625;
        let x = radius * f.cos();
        let y = radius * f.sin();
        let z = (((i & 31) as f32) - 16.0) * 0.03125;
        pos.push([x, y, z, 0.75]);
        vel.push([-y * 0.35, x * 0.35, 0.05 * (f * 0.5).cos(), 1.0]);
    }
    (pos, vel)
}

fn simulate_particle_cpu(mut pos: [f32; 4], mut vel: [f32; 4], frames: u32, dt: f32) -> [f32; 4] {
    for f in 0..frames {
        let dist_sq = pos[0] * pos[0] + pos[1] * pos[1] + pos[2] * pos[2] + 0.25;
        let inv_dist = 1.0 / dist_sq.sqrt();
        let g = -0.45 * inv_dist * inv_dist * inv_dist;
        let gx = pos[0] * g;
        let gy = pos[1] * g;
        let gz = pos[2] * g;
        let sx = -pos[1] * 0.18;
        let sy = pos[0] * 0.18;
        let sz = (0.15 * (pos[2] + (f as f32) * 0.015625).sin()) * 0.18;

        let vx = (vel[0] + (gx + sx) * dt) * 0.996;
        let vy = (vel[1] + (gy + sy) * dt) * 0.996;
        let vz = (vel[2] + (gz + sz) * dt) * 0.996;
        let px = pos[0] + vx * dt;
        let py = pos[1] + vy * dt;
        let pz = pos[2] + vz * dt;
        let energy = (0.4 + 0.5 * (vx * vx + vy * vy + vz * vz)).clamp(0.2, 2.0);
        pos = [px, py, pz, energy];
        vel = [vx, vy, vz, vel[3]];
    }
    pos
}

fn shade_pixel_cpu(
    px: u32,
    py: u32,
    width: u32,
    height: u32,
    frame_idx: u32,
    lights: &[[f32; 4]],
) -> f32 {
    let u = (px as f32 + 0.5) / (width as f32) * 2.0 - 1.0;
    let v = (py as f32 + 0.5) / (height as f32) * 2.0 - 1.0;
    let phase = (frame_idx as f32) * 0.015625;

    let nx = 0.25 * (u * 6.0 + phase).sin() + 0.12 * (u * 13.0 - v * 9.0 + phase * 1.5).sin();
    let ny = 0.25 * (v * 6.0 - phase).cos() + 0.12 * (v * 11.0 + u * 7.0 - phase * 1.3).cos();
    let n_inv = 1.0 / (nx * nx + ny * ny + 1.0).sqrt();
    let normal = [nx * n_inv, ny * n_inv, n_inv];

    let surf = [u * 1.6, v * 0.9, 0.0_f32];
    let v_raw = [-surf[0], -surf[1], 2.2_f32];
    let v_inv = 1.0 / (v_raw[0] * v_raw[0] + v_raw[1] * v_raw[1] + v_raw[2] * v_raw[2]).sqrt();
    let view = [v_raw[0] * v_inv, v_raw[1] * v_inv, v_raw[2] * v_inv];
    let ndotv = (normal[0] * view[0] + normal[1] * view[1] + normal[2] * view[2]).max(0.05);
    let fresnel = (1.0 - ndotv).powf(3.0);

    let mut acc = [0.04_f32, 0.045, 0.055];
    for (i, l) in lights.iter().take(64).enumerate() {
        let to_l = [
            l[0] - surf[0],
            l[1] - surf[1],
            (0.65 + 0.25 * l[2]) - surf[2],
        ];
        let dist_sq = to_l[0] * to_l[0] + to_l[1] * to_l[1] + to_l[2] * to_l[2] + 0.12;
        let inv_d = 1.0 / dist_sq.sqrt();
        let ldir = [to_l[0] * inv_d, to_l[1] * inv_d, to_l[2] * inv_d];
        let ndotl = (normal[0] * ldir[0] + normal[1] * ldir[1] + normal[2] * ldir[2]).max(0.0);
        let h_raw = [ldir[0] + view[0], ldir[1] + view[1], ldir[2] + view[2]];
        let h_inv = 1.0 / (h_raw[0] * h_raw[0] + h_raw[1] * h_raw[1] + h_raw[2] * h_raw[2]).sqrt();
        let ndoth = (normal[0] * h_raw[0] * h_inv
            + normal[1] * h_raw[1] * h_inv
            + normal[2] * h_raw[2] * h_inv)
            .max(0.0);
        let spec_broad = ndoth.powf(16.0);
        let spec_sharp = ndoth.powf(64.0);
        let fi = i as f32;
        let tint = [
            0.6 + 0.4 * (fi * 0.7).sin(),
            0.6 + 0.4 * (fi * 0.9).cos(),
            0.7 + 0.3 * (fi * 1.3 + 1.0).sin(),
        ];
        let atten = l[3] / dist_sq;
        let brdf = ndotl * 0.70 + spec_broad * (0.35 + 0.25 * fresnel) + spec_sharp * 0.30;
        let contrib = brdf * atten;
        for c in 0..3 {
            acc[c] += tint[c] * contrib;
        }
    }

    let vig = (1.0 - 0.18 * (u * u + v * v)).clamp(0.5, 1.0);
    let mut mapped = [0.0_f32; 3];
    for c in 0..3 {
        let x = acc[c];
        let num = x * (2.51 * x + 0.03);
        let den = x * (2.43 * x + 0.59) + 0.14;
        mapped[c] = (num / den).clamp(0.0, 1.0) * vig;
    }
    mapped[0] * 0.2126 + mapped[1] * 0.7152 + mapped[2] * 0.0722
}

fn run_frame_pacing_sim(
    ctx: &GpuContext,
    config: &RunConfig,
) -> Result<IterationMeasurement, String> {
    let (frames, particle_count, width, height) = if config.quick {
        (60_u32, 16_384_u32, 320_u32, 180_u32)
    } else {
        (360_u32, 65_536_u32, 1920_u32, 1080_u32)
    };
    let dt = 1.0_f32 / 120.0;
    let (init_pos, init_vel) = init_particles(particle_count as usize);

    let wg_x = width.div_ceil(16);
    let wg_y = height.div_ceil(16);
    let num_shade_wgs = (wg_x * wg_y) as usize;

    let init_params = FrameParams {
        frame_idx: 0,
        particle_count,
        width,
        height,
        dt,
        _pad1: 0.0,
        _pad2: 0.0,
        _pad3: 0.0,
    };
    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frame-params"),
            contents: bytemuck::bytes_of(&init_params),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
    let pos_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frame-particles-pos"),
            contents: bytemuck::cast_slice(&init_pos),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        });
    let vel_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frame-particles-vel"),
            contents: bytemuck::cast_slice(&init_vel),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let checksum_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame-wg-checksums"),
        size: (num_shade_wgs * std::mem::size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let sample_pixels_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame-sample-pixels"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let particle_pipe =
        create_simple_compute_pipeline(ctx, "frame-particle", FRAME_PARTICLE_WGSL, "main");
    let shade_pipe = create_simple_compute_pipeline(ctx, "frame-shade", FRAME_SHADE_WGSL, "main");

    let particle_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame-particle-bg"),
        layout: &particle_pipe.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: pos_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: vel_buf.as_entire_binding(),
            },
        ],
    });
    let shade_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame-shade-bg"),
        layout: &shade_pipe.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: pos_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: checksum_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: sample_pixels_buf.as_entire_binding(),
            },
        ],
    });

    let query_count = frames * 2;
    let query_set = if ctx.supports_timestamp_query && query_count <= wgpu::QUERY_SET_MAX_QUERIES {
        Some(ctx.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("frame-pacing-ts"),
            ty: wgpu::QueryType::Timestamp,
            count: query_count,
        }))
    } else {
        None
    };

    let particle_wgs = particle_count.div_ceil(256);
    let mut wall_frame_ms = Vec::with_capacity(frames as usize);

    for f in 0..frames {
        let p = FrameParams {
            frame_idx: f,
            ..init_params
        };
        ctx.queue
            .write_buffer(&params_buf, 0, bytemuck::bytes_of(&p));

        let mut enc = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame-sim-enc"),
            });
        {
            let mut pass1 = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("frame-particles"),
                timestamp_writes: query_set
                    .as_ref()
                    .map(|qs| wgpu::ComputePassTimestampWrites {
                        query_set: qs,
                        beginning_of_pass_write_index: Some(f * 2),
                        end_of_pass_write_index: None,
                    }),
            });
            pass1.set_pipeline(&particle_pipe);
            pass1.set_bind_group(0, &particle_bg, &[]);
            pass1.dispatch_workgroups(particle_wgs, 1, 1);
        }
        {
            let mut pass2 = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("frame-shade"),
                timestamp_writes: query_set
                    .as_ref()
                    .map(|qs| wgpu::ComputePassTimestampWrites {
                        query_set: qs,
                        beginning_of_pass_write_index: None,
                        end_of_pass_write_index: Some(f * 2 + 1),
                    }),
            });
            pass2.set_pipeline(&shade_pipe);
            pass2.set_bind_group(0, &shade_bg, &[]);
            pass2.dispatch_workgroups(wg_x, wg_y, 1);
        }

        let cmd = enc.finish();
        let t0 = Instant::now();
        ctx.queue.submit(Some(cmd));
        ctx.poll_wait()?;
        wall_frame_ms.push((t0.elapsed().as_secs_f64() * 1000.0).max(1e-4));
    }

    let (frame_times_ms, used_ts) =
        resolve_frame_times(ctx, query_set.as_ref(), frames, &wall_frame_ms)?;

    let stats = compute_frame_pacing_stats(&frame_times_ms)
        .ok_or_else(|| "frame pacing produced no valid frame durations".to_string())?;

    // Verification: readback first 64 particles, 4 sample pixels, and all accumulated workgroup checksums.
    let pos_bytes = ctx.read_buffer_slice(&pos_buf, 0, (64 * 16) as u64)?;
    let gpu_lights: &[[f32; 4]] = bytemuck::cast_slice(&pos_bytes);
    let sample_pixels = ctx.read_buffer_f32(&sample_pixels_buf, 0, 4)?;
    let wg_checksums = ctx.read_buffer_f32(&checksum_buf, 0, num_shade_wgs)?;

    let (max_err, total_luma, ok) = verify_frame_pacing_outputs(
        &init_pos[..8],
        &init_vel[..8],
        gpu_lights,
        &sample_pixels,
        &wg_checksums,
        frames,
        width,
        height,
        dt,
    );
    black_box(total_luma);

    let mut attributes = ctx.base_attributes(used_ts);
    attributes.insert("series_unit".into(), "ms".into());

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("avg_fps".into(), stats.avg_fps);
    extra_metrics.insert("one_percent_low_fps".into(), stats.one_percent_low_fps);
    extra_metrics.insert(
        "point_one_percent_low_fps".into(),
        stats.point_one_percent_low_fps,
    );
    extra_metrics.insert("avg_frame_ms".into(), stats.avg_frame_ms);
    extra_metrics.insert("p95_frame_ms".into(), stats.p95_frame_ms);
    extra_metrics.insert("p99_frame_ms".into(), stats.p99_frame_ms);

    let series_points = vec![
        SeriesPoint {
            x_label: "P50".into(),
            x_value: 50.0,
            y_value: stats.p50_frame_ms,
        },
        SeriesPoint {
            x_label: "P90".into(),
            x_value: 90.0,
            y_value: stats.p90_frame_ms,
        },
        SeriesPoint {
            x_label: "P95".into(),
            x_value: 95.0,
            y_value: stats.p95_frame_ms,
        },
        SeriesPoint {
            x_label: "P99".into(),
            x_value: 99.0,
            y_value: stats.p99_frame_ms,
        },
        SeriesPoint {
            x_label: "P99.9".into(),
            x_value: 99.9,
            y_value: stats.p999_frame_ms,
        },
    ];

    Ok(IterationMeasurement {
        value: stats.avg_fps,
        checksum: Some(format!(
            "frames={frames}, luma={total_luma:.2}, max_err={max_err:.2e}"
        )),
        verification_ok: ok,
        expected_checksum: Some(format!(
            "frames={frames}, max_err<{FRAME_SIM_ERR_LIMIT:.0e}"
        )),
        series_points,
        attributes,
        extra_metrics,
    })
}

fn resolve_frame_times(
    ctx: &GpuContext,
    query_set: Option<&wgpu::QuerySet>,
    frames: u32,
    wall_frame_ms: &[f64],
) -> Result<(Vec<f64>, bool), String> {
    let Some(qs) = query_set else {
        return Ok((wall_frame_ms.to_vec(), false));
    };

    let count = (frames * 2) as usize;
    let resolve_size = (count * std::mem::size_of::<u64>()) as u64;
    let resolve_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame-ts-resolve"),
        size: resolve_size,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut enc = ctx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame-ts-resolve-enc"),
        });
    enc.resolve_query_set(qs, 0..(frames * 2), &resolve_buf, 0);
    ctx.queue.submit(Some(enc.finish()));
    let ticks = ctx.read_buffer_u64(&resolve_buf, 0, count)?;

    let mut gpu_ms = Vec::with_capacity(frames as usize);
    for f in 0..(frames as usize) {
        let t0 = ticks[f * 2];
        let t1 = ticks[f * 2 + 1];
        if t1 <= t0 {
            return Ok((wall_frame_ms.to_vec(), false));
        }
        let ms = ((t1 - t0) as f64 * ctx.timestamp_period_ns) * 1e-6;
        if !ms.is_finite() || ms <= 0.0 {
            return Ok((wall_frame_ms.to_vec(), false));
        }
        gpu_ms.push(ms);
    }
    Ok((gpu_ms, true))
}

#[allow(clippy::too_many_arguments)]
fn verify_frame_pacing_outputs(
    init_pos: &[[f32; 4]],
    init_vel: &[[f32; 4]],
    gpu_lights: &[[f32; 4]],
    sample_pixels: &[f32],
    wg_checksums: &[f32],
    frames: u32,
    width: u32,
    height: u32,
    dt: f32,
) -> (f32, f64, bool) {
    let mut max_err = 0.0_f32;
    let mut ok = true;

    for i in 0..init_pos.len().min(gpu_lights.len()) {
        let expected = simulate_particle_cpu(init_pos[i], init_vel[i], frames, dt);
        for c in 0..4 {
            let actual = gpu_lights[i][c];
            if !actual.is_finite() {
                ok = false;
                max_err = f32::INFINITY;
            } else {
                max_err = max_err.max((actual - expected[c]).abs());
            }
        }
    }

    let coords = [
        (0_u32, 0_u32),
        (width / 2, height / 2),
        (width - 1, 0),
        (width - 1, height - 1),
    ];
    let last_frame = frames.saturating_sub(1);
    for (idx, &(px, py)) in coords.iter().enumerate() {
        let expected = shade_pixel_cpu(px, py, width, height, last_frame, gpu_lights);
        let actual = sample_pixels[idx];
        if !actual.is_finite() {
            ok = false;
            max_err = f32::INFINITY;
        } else {
            max_err = max_err.max((actual - expected).abs());
        }
    }

    let mut total_luma = 0.0_f64;
    for &sum in wg_checksums {
        if !sum.is_finite() || sum <= 0.0 {
            ok = false;
        } else {
            total_luma += f64::from(sum);
        }
    }

    ok = ok && max_err < FRAME_SIM_ERR_LIMIT && total_luma > 0.0;
    (max_err, total_luma, ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute_workload;
    use caliper_core::VerificationStatus;

    #[test]
    fn verification_helpers_reject_corrupted_gpu_outputs() {
        // FP32 output corruption detected.
        let rounds = 32;
        let mut fp32_vals: Vec<f32> = (0..16)
            .map(|i| expected_fp32_workgroup_sum(FP32_ALPHA, rounds, i) as f32)
            .collect();
        assert!(verify_fp32_outputs(&fp32_vals, FP32_ALPHA, rounds).1);
        fp32_vals[7] += 1.0;
        assert!(!verify_fp32_outputs(&fp32_vals, FP32_ALPHA, rounds).1);

        // VRAM Triad corruption detected.
        let good = [9.0_f32; 8];
        let mut bad = [9.0_f32; 8];
        bad[3] = 8.75;
        assert!(verify_vram_triad_samples(&[&good]).1);
        assert!(!verify_vram_triad_samples(&[&good, &bad]).1);

        // FP16 GEMM corruption detected.
        let n = 64;
        let mut c_ref = vec![0.0_f32; n * n];
        for r in 0..n {
            for c in 0..n {
                let mut acc = 0.0_f64;
                for k in 0..n {
                    acc += f64::from(gemm_a_val(r, k)) * f64::from(gemm_b_val(k, c));
                }
                c_ref[r * n + c] = acc as f32;
            }
        }
        let ok_check = verify_fp16_gemm_result(n, &c_ref);
        assert!(ok_check.passed, "rel_err={}", ok_check.residual_rel_err);
        // Corrupt a single element NOT in the 16 spot-check coordinates -> caught by bilinear Freivalds sum!
        c_ref[1] += 2.5;
        let bad_check = verify_fp16_gemm_result(n, &c_ref);
        assert!(!bad_check.passed);
    }

    #[test]
    fn gpu_verification_failure_triggers_failed_status_via_execute_workload() {
        struct CorruptedGpuMock;
        impl Workload for CorruptedGpuMock {
            fn id(&self) -> &'static str {
                "gpu.corrupted_mock.v1"
            }
            fn display_name(&self) -> &'static str {
                "Corrupted GPU Mock"
            }
            fn subsystem(&self) -> Subsystem {
                Subsystem::Gpu
            }
            fn unit(&self) -> MetricUnit {
                MetricUnit::Gflops
            }
            fn direction(&self) -> ScoreDirection {
                ScoreDirection::HigherIsBetter
            }
            fn reference_value(&self) -> f64 {
                1000.0
            }
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                let (err, ok) = verify_fp32_outputs(&[0.0_f32; 4], FP32_ALPHA, 32);
                IterationMeasurement {
                    value: 100.0,
                    checksum: Some(format!("max_rel_err={err:.2e}")),
                    verification_ok: ok,
                    expected_checksum: Some("max_rel_err<1e-5".into()),
                    ..IterationMeasurement::new(100.0)
                }
            }
        }

        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            ..RunConfig::default()
        };
        let res = execute_workload(&CorruptedGpuMock, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::Failed { .. }
        ));
    }

    #[test]
    fn all_five_gpu_workloads_smoke_and_verify_in_quick_mode() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            ..RunConfig::default()
        };
        let workloads: Vec<Box<dyn Workload>> = vec![
            Box::new(GpuFp32ComputeWorkload),
            Box::new(GpuFp16GemmWorkload),
            Box::new(GpuVramBandwidthWorkload),
            Box::new(GpuPcieTransferWorkload),
            Box::new(GpuFramePacingSimWorkload),
        ];

        for w in workloads {
            let res = execute_workload(w.as_ref(), &cfg);
            if res.attributes.get("gpu_status").map(String::as_str) == Some("unavailable") {
                assert!(matches!(
                    res.verification,
                    VerificationStatus::NotApplicable
                ));
                continue;
            }
            assert!(
                matches!(res.verification, VerificationStatus::Passed { .. }),
                "workload {} failed verification: {:?}",
                res.workload_id,
                res.verification
            );
            assert!(
                res.summary.primary() > 0.0,
                "workload {} produced non-positive metric: {}",
                res.workload_id,
                res.summary.primary()
            );
            assert!(res.attributes.contains_key("gpu_adapter"));
            assert!(res.attributes.contains_key("gpu_backend"));
            assert!(res.attributes.contains_key("gpu_device_type"));
            assert!(res.attributes.contains_key("gpu_timing"));

            if res.workload_id == "gpu.fp16_gemm.v1" {
                assert!(res.attributes.contains_key("gpu_fp16_mode"));
            }
            if res.workload_id == "gpu.frame_pacing_sim.v1" {
                assert_eq!(res.series_points.len(), 5);
                assert_eq!(
                    res.attributes.get("series_unit").map(String::as_str),
                    Some("ms")
                );
                assert!(res.extra_metrics["avg_fps"] > 0.0);
                assert!(res.extra_metrics["one_percent_low_fps"] > 0.0);
                assert!(res.extra_metrics["point_one_percent_low_fps"] > 0.0);
                assert!(res.extra_metrics["p99_frame_ms"] > 0.0);
            }
        }
    }
}
