use crate::IterationMeasurement;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Instant;

/// Pure-data summary of a discovered `wgpu` adapter for deterministic ranking and unit testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterCandidate {
    pub name: String,
    pub device_type: wgpu::DeviceType,
    pub backend: wgpu::Backend,
}

impl From<&wgpu::AdapterInfo> for AdapterCandidate {
    fn from(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            device_type: info.device_type,
            backend: info.backend,
        }
    }
}

/// Priority rank for adapter device types: `DiscreteGpu > IntegratedGpu > VirtualGpu > Other > Cpu`.
pub fn device_type_rank(device_type: wgpu::DeviceType) -> u8 {
    match device_type {
        wgpu::DeviceType::DiscreteGpu => 4,
        wgpu::DeviceType::IntegratedGpu => 3,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 1,
        wgpu::DeviceType::Cpu => 0,
    }
}

/// Deterministically selects the best adapter index from `candidates`.
///
/// Priority order: `DiscreteGpu > IntegratedGpu > VirtualGpu > Other > Cpu` (tie-breaking by
/// earliest index). When `filter` is non-empty, only adapters whose name contains `filter`
/// (case-insensitive substring match) are eligible; if none match, returns `None`.
pub fn select_best_adapter_index(
    candidates: &[AdapterCandidate],
    filter: Option<&str>,
) -> Option<usize> {
    let needle = filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    candidates
        .iter()
        .enumerate()
        .filter(|(_, cand)| match &needle {
            Some(pat) => cand.name.to_ascii_lowercase().contains(pat),
            None => true,
        })
        .max_by(|(idx_a, a), (idx_b, b)| {
            device_type_rank(a.device_type)
                .cmp(&device_type_rank(b.device_type))
                .then_with(|| idx_b.cmp(idx_a))
        })
        .map(|(idx, _)| idx)
}

/// Stable lowercase attribute string for a `wgpu::Backend`.
pub fn backend_label(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Dx12 => "dx12",
        wgpu::Backend::Vulkan => "vulkan",
        wgpu::Backend::Metal => "metal",
        wgpu::Backend::Gl => "gl",
        wgpu::Backend::BrowserWebGpu => "webgpu",
        wgpu::Backend::Noop => "noop",
    }
}

/// Stable lowercase attribute string for a `wgpu::DeviceType`.
pub fn device_type_label(device_type: wgpu::DeviceType) -> &'static str {
    match device_type {
        wgpu::DeviceType::DiscreteGpu => "discrete_gpu",
        wgpu::DeviceType::IntegratedGpu => "integrated_gpu",
        wgpu::DeviceType::VirtualGpu => "virtual_gpu",
        wgpu::DeviceType::Cpu => "cpu",
        wgpu::DeviceType::Other => "other",
    }
}

/// Shared `wgpu` GPU compute device context reused across workloads within a run.
pub struct GpuContext {
    pub info: wgpu::AdapterInfo,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub limits: wgpu::Limits,
    pub supports_timestamp_query: bool,
    pub supports_shader_f16: bool,
    pub timestamp_period_ns: f64,
}

type GpuContextCacheMap = BTreeMap<Option<String>, Result<Arc<GpuContext>, String>>;

static GPU_CONTEXT_CACHE: OnceLock<Mutex<GpuContextCacheMap>> = OnceLock::new();

/// Returns a cached `GpuContext` for the requested adapter filter (or initializes one).
pub fn get_or_init_gpu_context(filter: Option<&str>) -> Result<Arc<GpuContext>, String> {
    let key = filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let cache = GPU_CONTEXT_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return cached.clone();
    }

    let created = init_gpu_context(key.as_deref());
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, created.clone());
    }
    created
}

fn backend_search_order() -> &'static [wgpu::Backends] {
    #[cfg(target_os = "windows")]
    {
        &[wgpu::Backends::DX12, wgpu::Backends::VULKAN]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &[
            wgpu::Backends::VULKAN,
            wgpu::Backends::METAL,
            wgpu::Backends::GL,
        ]
    }
}

fn init_gpu_context(filter: Option<&str>) -> Result<Arc<GpuContext>, String> {
    let enabled = wgpu::Instance::enabled_backend_features();
    let mut last_reason = String::from("no hardware GPU adapter available");

    for &backends in backend_search_order() {
        if !enabled.intersects(backends) {
            continue;
        }
        match try_init_backend(backends, filter) {
            Ok(Some(ctx)) => return Ok(Arc::new(ctx)),
            Ok(None) => {}
            Err(err) => last_reason = err,
        }
    }

    if let Some(pat) = filter {
        Err(format!(
            "no GPU adapter matched --gpu filter '{pat}' ({last_reason})"
        ))
    } else {
        Err(last_reason)
    }
}

fn try_init_backend(
    backends: wgpu::Backends,
    filter: Option<&str>,
) -> Result<Option<GpuContext>, String> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    // Keep benchmark execution free of debug layer / FXC skip-optimization overhead.
    desc.flags = wgpu::InstanceFlags::empty();
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Auto;

    let instance = wgpu::Instance::new(desc);
    let mut adapters = pollster::block_on(instance.enumerate_adapters(backends));
    if adapters.is_empty() {
        return Ok(None);
    }

    // In default mode (no explicit --gpu filter), ignore CPU software adapters (e.g. WARP)
    // so headless machines gracefully degrade instead of silently benchmarking a CPU rasterizer.
    if filter.is_none() {
        adapters.retain(|a| !matches!(a.get_info().device_type, wgpu::DeviceType::Cpu));
        if adapters.is_empty() {
            return Ok(None);
        }
    }

    let candidates: Vec<AdapterCandidate> = adapters
        .iter()
        .map(|a| AdapterCandidate::from(&a.get_info()))
        .collect();
    let Some(best_idx) = select_best_adapter_index(&candidates, filter) else {
        return Ok(None);
    };

    let adapter = &adapters[best_idx];
    let info = adapter.get_info();
    let optional_features =
        adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::SHADER_F16);

    let (device, queue) = request_device_with_fallback(adapter, optional_features)?;
    let limits = device.limits();
    let timestamp_period_ns = f64::from(queue.get_timestamp_period());
    let supports_timestamp_query = device.features().contains(wgpu::Features::TIMESTAMP_QUERY)
        && timestamp_period_ns.is_finite()
        && timestamp_period_ns > 0.0;
    let supports_shader_f16 = device.features().contains(wgpu::Features::SHADER_F16);

    Ok(Some(GpuContext {
        info,
        device,
        queue,
        limits,
        supports_timestamp_query,
        supports_shader_f16,
        timestamp_period_ns,
    }))
}

fn request_device_with_fallback(
    adapter: &wgpu::Adapter,
    required_features: wgpu::Features,
) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let primary_desc = wgpu::DeviceDescriptor {
        label: Some("caliper-gpu-device"),
        required_features,
        required_limits: adapter.limits(),
        ..Default::default()
    };
    if let Ok(pair) = pollster::block_on(adapter.request_device(&primary_desc)) {
        return Ok(pair);
    }

    let fallback_desc = wgpu::DeviceDescriptor {
        label: Some("caliper-gpu-device-fallback"),
        required_features,
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    };
    pollster::block_on(adapter.request_device(&fallback_desc))
        .map_err(|e| format!("failed to request wgpu device: {e}"))
}

impl GpuContext {
    /// Standard structured attributes attached to every GPU workload result.
    pub fn base_attributes(&self, used_timestamp_query: bool) -> BTreeMap<String, String> {
        let mut attrs = BTreeMap::new();
        attrs.insert("gpu_adapter".into(), self.info.name.clone());
        attrs.insert(
            "gpu_backend".into(),
            backend_label(self.info.backend).into(),
        );
        attrs.insert(
            "gpu_device_type".into(),
            device_type_label(self.info.device_type).into(),
        );
        attrs.insert(
            "gpu_timing".into(),
            if used_timestamp_query {
                "timestamp_query".into()
            } else {
                "wall_clock".into()
            },
        );
        attrs
    }

    /// Blocks until all submitted GPU work on this device has finished.
    pub fn poll_wait(&self) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map(|_| ())
            .map_err(|e| format!("device poll failed: {e:?}"))
    }

    /// Maps an existing `MAP_READ` staging buffer and copies `size` bytes out to host memory.
    pub fn map_buffer_read_bytes(
        &self,
        staging: &wgpu::Buffer,
        size: u64,
    ) -> Result<Vec<u8>, String> {
        let slice = staging.slice(..size);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.poll_wait()?;
        rx.recv()
            .map_err(|e| format!("map_async channel closed: {e}"))?
            .map_err(|e| format!("buffer map_async read failed: {e}"))?;

        let view = slice
            .get_mapped_range()
            .map_err(|e| format!("get_mapped_range failed: {e}"))?;
        let bytes = view.to_vec();
        drop(view);
        staging.unmap();
        Ok(bytes)
    }

    /// Maps an existing `MAP_WRITE` staging buffer and passes the write-only view to `write_fn`.
    pub fn map_buffer_write(
        &self,
        staging: &wgpu::Buffer,
        write_fn: impl FnOnce(&mut wgpu::BufferViewMut),
    ) -> Result<(), String> {
        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Write, move |res| {
            let _ = tx.send(res);
        });
        self.poll_wait()?;
        rx.recv()
            .map_err(|e| format!("map_async write channel closed: {e}"))?
            .map_err(|e| format!("buffer map_async write failed: {e}"))?;

        let mut view = slice
            .get_mapped_range_mut()
            .map_err(|e| format!("get_mapped_range_mut failed: {e}"))?;
        write_fn(&mut view);
        drop(view);
        staging.unmap();
        Ok(())
    }

    /// Copies `[offset..offset + size]` from `src` into a temporary `MAP_READ` staging buffer
    /// and returns the bytes on the CPU.
    pub fn read_buffer_slice(
        &self,
        src: &wgpu::Buffer,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>, String> {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("caliper-readback-staging"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("caliper-readback-encoder"),
            });
        encoder.copy_buffer_to_buffer(src, offset, &staging, 0, size);
        self.queue.submit(Some(encoder.finish()));
        self.map_buffer_read_bytes(&staging, size)
    }

    /// Reads `count` `f32` values from `src` starting at `offset_bytes`.
    pub fn read_buffer_f32(
        &self,
        src: &wgpu::Buffer,
        offset_bytes: u64,
        count: usize,
    ) -> Result<Vec<f32>, String> {
        let size = (count * std::mem::size_of::<f32>()) as u64;
        let bytes = self.read_buffer_slice(src, offset_bytes, size)?;
        Ok(bytemuck::cast_slice::<u8, f32>(&bytes).to_vec())
    }

    /// Reads `count` `u64` values from `src` starting at `offset_bytes`.
    pub fn read_buffer_u64(
        &self,
        src: &wgpu::Buffer,
        offset_bytes: u64,
        count: usize,
    ) -> Result<Vec<u64>, String> {
        let size = (count * std::mem::size_of::<u64>()) as u64;
        let bytes = self.read_buffer_slice(src, offset_bytes, size)?;
        Ok(bytemuck::cast_slice::<u8, u64>(&bytes).to_vec())
    }

    /// Records and executes a single compute pass, returning `(elapsed_secs, used_timestamp_query)`.
    ///
    /// Uses `ComputePassTimestampWrites` when `ts` is provided and produces a valid delta;
    /// otherwise falls back cleanly to synchronized wall-clock timing.
    pub fn time_compute_pass(
        &self,
        label: &str,
        ts: Option<&TimestampQueryHelper>,
        record: impl FnOnce(&mut wgpu::ComputePass<'_>),
    ) -> Result<(f64, bool), String> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: ts.map(TimestampQueryHelper::timestamp_writes),
            });
            record(&mut pass);
        }
        if let Some(helper) = ts {
            helper.resolve(&mut encoder);
        }

        let cmd = encoder.finish();
        let wall_start = Instant::now();
        self.queue.submit(Some(cmd));
        self.poll_wait()?;
        let wall_secs = wall_start.elapsed().as_secs_f64().max(1e-9);

        if let Some(helper) = ts
            && let Some(gpu_secs) = helper.read_elapsed_secs(self)?
            && gpu_secs > 0.0
            && gpu_secs.is_finite()
        {
            return Ok((gpu_secs, true));
        }

        Ok((wall_secs, false))
    }
}

/// Reusable 2-slot timestamp query set + resolve/readback buffers for pass-level GPU timing.
pub struct TimestampQueryHelper {
    query_set: wgpu::QuerySet,
    resolve_buf: wgpu::Buffer,
    readback_buf: wgpu::Buffer,
}

impl TimestampQueryHelper {
    /// Creates a timestamp helper if the device supports `Features::TIMESTAMP_QUERY`.
    pub fn new(ctx: &GpuContext, label: &str) -> Option<Self> {
        if !ctx.supports_timestamp_query {
            return None;
        }
        let query_set = ctx.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some(label),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolve_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("caliper-ts-resolve"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("caliper-ts-readback"),
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            query_set,
            resolve_buf,
            readback_buf,
        })
    }

    pub fn timestamp_writes(&self) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        }
    }

    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.resolve_query_set(&self.query_set, 0..2, &self.resolve_buf, 0);
        encoder.copy_buffer_to_buffer(&self.resolve_buf, 0, &self.readback_buf, 0, 16);
    }

    pub fn read_elapsed_secs(&self, ctx: &GpuContext) -> Result<Option<f64>, String> {
        let bytes = ctx.map_buffer_read_bytes(&self.readback_buf, 16)?;
        let ticks = bytemuck::cast_slice::<u8, u64>(&bytes);
        if ticks.len() == 2 && ticks[1] > ticks[0] {
            let delta_ns = (ticks[1] - ticks[0]) as f64 * ctx.timestamp_period_ns;
            Ok(Some(delta_ns * 1e-9))
        } else {
            Ok(None)
        }
    }
}

/// Graceful degradation measurement used on headless systems or when no GPU adapter matches.
///
/// Leaves `checksum = None` and `verification_ok = true` so `execute_workload` records
/// `VerificationStatus::NotApplicable`, tags `attributes["gpu_status"] = "unavailable"`,
/// and allows `collect_result_warnings` to surface a friendly diagnostic warning.
pub fn unavailable_gpu_measurement(reason: &str) -> IterationMeasurement {
    let mut attributes = BTreeMap::new();
    attributes.insert("gpu_status".into(), "unavailable".into());
    attributes.insert("gpu_error".into(), reason.to_string());
    IterationMeasurement {
        value: 0.0,
        checksum: None,
        verification_ok: true,
        expected_checksum: None,
        series_points: Vec::new(),
        attributes,
        extra_metrics: BTreeMap::new(),
    }
}

/// Runtime error measurement when a GPU was acquired but a compute/readback operation failed.
pub fn gpu_runtime_error_measurement(
    ctx: &GpuContext,
    context: &str,
    err: &str,
) -> IterationMeasurement {
    IterationMeasurement {
        value: 0.0,
        checksum: Some(format!("{context}: {err}")),
        verification_ok: false,
        expected_checksum: Some("gpu_compute=ok".into()),
        attributes: ctx.base_attributes(false),
        ..IterationMeasurement::new(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_best_adapter_prefers_discrete_over_integrated_virtual_and_cpu() {
        let candidates = vec![
            AdapterCandidate {
                name: "Microsoft Basic Render Driver".into(),
                device_type: wgpu::DeviceType::Cpu,
                backend: wgpu::Backend::Dx12,
            },
            AdapterCandidate {
                name: "GameViewer Virtual Display Adapter".into(),
                device_type: wgpu::DeviceType::VirtualGpu,
                backend: wgpu::Backend::Dx12,
            },
            AdapterCandidate {
                name: "AMD Radeon(TM) Graphics".into(),
                device_type: wgpu::DeviceType::IntegratedGpu,
                backend: wgpu::Backend::Dx12,
            },
            AdapterCandidate {
                name: "NVIDIA GeForce RTX 5070".into(),
                device_type: wgpu::DeviceType::DiscreteGpu,
                backend: wgpu::Backend::Dx12,
            },
        ];

        assert_eq!(select_best_adapter_index(&candidates, None), Some(3));
        assert_eq!(select_best_adapter_index(&candidates, Some("   ")), Some(3));

        // Without DiscreteGpu, IntegratedGpu beats VirtualGpu and Cpu.
        assert_eq!(select_best_adapter_index(&candidates[..3], None), Some(2));
        // Without Discrete/Integrated, VirtualGpu beats Cpu.
        assert_eq!(select_best_adapter_index(&candidates[..2], None), Some(1));
        // Only Cpu remaining.
        assert_eq!(select_best_adapter_index(&candidates[..1], None), Some(0));
        // Empty list.
        assert_eq!(select_best_adapter_index(&[], None), None);
    }

    #[test]
    fn select_best_adapter_applies_case_insensitive_substring_filter() {
        let candidates = vec![
            AdapterCandidate {
                name: "NVIDIA GeForce RTX 5070".into(),
                device_type: wgpu::DeviceType::DiscreteGpu,
                backend: wgpu::Backend::Dx12,
            },
            AdapterCandidate {
                name: "AMD Radeon(TM) Graphics".into(),
                device_type: wgpu::DeviceType::IntegratedGpu,
                backend: wgpu::Backend::Dx12,
            },
            AdapterCandidate {
                name: "AMD Radeon RX 7900 XTX".into(),
                device_type: wgpu::DeviceType::DiscreteGpu,
                backend: wgpu::Backend::Dx12,
            },
        ];

        // Substring match overrides higher-ranked non-matching adapter.
        assert_eq!(
            select_best_adapter_index(&candidates, Some("graphics")),
            Some(1)
        );
        // When multiple adapters match filter, DiscreteGpu still beats IntegratedGpu.
        assert_eq!(
            select_best_adapter_index(&candidates, Some("RADEON")),
            Some(2)
        );
        assert_eq!(
            select_best_adapter_index(&candidates, Some("5070")),
            Some(0)
        );
        // Non-matching filter returns None.
        assert_eq!(
            select_best_adapter_index(&candidates, Some("Intel Arc")),
            None
        );
    }
}
