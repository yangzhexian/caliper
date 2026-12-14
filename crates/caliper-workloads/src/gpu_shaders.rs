use bytemuck::{Pod, Zeroable};

/// Uniform parameters for `gpu.fp32_compute.v1`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Fp32Params {
    pub alpha: f32,
    pub beta: f32,
    pub rounds: u32,
    pub wg_x: u32,
}

/// Uniform parameters for `gpu.fp16_gemm.v1`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GemmParams {
    pub n: u32,
    pub _pad1: u32,
    pub _pad2: u32,
    pub _pad3: u32,
}

/// Uniform parameters for `gpu.vram_bandwidth.v1`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct VramParams {
    pub len_vec4: u32,
    pub wg_x: u32,
    pub scalar: f32,
    pub _pad: u32,
}

/// Uniform parameters for `gpu.frame_pacing_sim.v1`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FrameParams {
    pub frame_idx: u32,
    pub particle_count: u32,
    pub width: u32,
    pub height: u32,
    pub dt: f32,
    pub _pad1: f32,
    pub _pad2: f32,
    pub _pad3: f32,
}

/// High arithmetic intensity FP32 FMA shader (8 independent `vec4<f32>` chains, 4x unrolled).
/// Each loop round executes `8 * 4 * 4 * 2 = 256` FLOPs per thread.
pub const FP32_COMPUTE_WGSL: &str = r#"
struct Fp32Params {
    alpha: f32,
    beta: f32,
    rounds: u32,
    wg_x: u32,
}

@group(0) @binding(0) var<uniform> params: Fp32Params;
@group(0) @binding(1) var<storage, read_write> wg_out: array<f32>;

var<workgroup> shared_sum: array<f32, 256>;

@compute @workgroup_size(256, 1, 1)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let wg_id = wg.y * params.wg_x + wg.x;
    let base = f32(lid.x & 63u) * 0.0078125 + f32(wg_id & 7u) * 0.0078125;

    var a0 = vec4<f32>(0.75 + base, 0.78125 + base, 0.8125 + base, 0.84375 + base);
    var a1 = a0 + vec4<f32>(0.015625);
    var a2 = a0 + vec4<f32>(0.03125);
    var a3 = a0 + vec4<f32>(0.046875);
    var a4 = a0 + vec4<f32>(0.0625);
    var a5 = a0 + vec4<f32>(0.078125);
    var a6 = a0 + vec4<f32>(0.09375);
    var a7 = a0 + vec4<f32>(0.109375);

    let av = vec4<f32>(params.alpha);
    let bv = vec4<f32>(params.beta);

    for (var r: u32 = 0u; r < params.rounds; r = r + 1u) {
        a0 = fma(a0, av, bv); a1 = fma(a1, av, bv); a2 = fma(a2, av, bv); a3 = fma(a3, av, bv);
        a4 = fma(a4, av, bv); a5 = fma(a5, av, bv); a6 = fma(a6, av, bv); a7 = fma(a7, av, bv);
        a0 = fma(a0, av, bv); a1 = fma(a1, av, bv); a2 = fma(a2, av, bv); a3 = fma(a3, av, bv);
        a4 = fma(a4, av, bv); a5 = fma(a5, av, bv); a6 = fma(a6, av, bv); a7 = fma(a7, av, bv);
        a0 = fma(a0, av, bv); a1 = fma(a1, av, bv); a2 = fma(a2, av, bv); a3 = fma(a3, av, bv);
        a4 = fma(a4, av, bv); a5 = fma(a5, av, bv); a6 = fma(a6, av, bv); a7 = fma(a7, av, bv);
        a0 = fma(a0, av, bv); a1 = fma(a1, av, bv); a2 = fma(a2, av, bv); a3 = fma(a3, av, bv);
        a4 = fma(a4, av, bv); a5 = fma(a5, av, bv); a6 = fma(a6, av, bv); a7 = fma(a7, av, bv);
    }

    let s = ((a0 + a1) + (a2 + a3)) + ((a4 + a5) + (a6 + a7));
    shared_sum[lid.x] = (s.x + s.y) + (s.z + s.w);
    workgroupBarrier();

    var stride: u32 = 128u;
    loop {
        if (lid.x < stride) {
            shared_sum[lid.x] = shared_sum[lid.x] + shared_sum[lid.x + stride];
        }
        workgroupBarrier();
        if (stride == 1u) {
            break;
        }
        stride = stride >> 1u;
    }

    if (lid.x == 0u) {
        wg_out[wg_id] = shared_sum[0];
    }
}
"#;

/// Native WGSL `enable f16;` shared-memory tiled 64x64 GEMM (`C_f32 = A_f16 * B_f16`).
pub const FP16_GEMM_NATIVE_WGSL: &str = r#"
enable f16;

struct GemmParams {
    n: u32,
    _pad1: u32,
    _pad2: u32,
    _pad3: u32,
}

@group(0) @binding(0) var<uniform> params: GemmParams;
@group(0) @binding(1) var<storage, read> a_mat: array<vec4<f16>>;
@group(0) @binding(2) var<storage, read> b_mat: array<vec4<f16>>;
@group(0) @binding(3) var<storage, read_write> c_mat: array<vec4<f32>>;

var<workgroup> tile_a: array<f16, 1024>;
var<workgroup> tile_b: array<vec4<f16>, 256>;

@compute @workgroup_size(16, 16, 1)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let n = params.n;
    let n_vec4 = n >> 2u;
    let wg_row = wg.y * 64u;
    let wg_col_vec4 = wg.x * 16u;

    let tid = lid.y * 16u + lid.x;
    let a_row_local = tid >> 2u;
    let a_k_vec4 = tid & 3u;
    let r_base = lid.y * 4u;

    var acc0 = vec4<f32>(0.0);
    var acc1 = vec4<f32>(0.0);
    var acc2 = vec4<f32>(0.0);
    var acc3 = vec4<f32>(0.0);

    var k_base: u32 = 0u;
    loop {
        if (k_base >= n) {
            break;
        }

        let a_loaded = a_mat[(wg_row + a_row_local) * n_vec4 + (k_base >> 2u) + a_k_vec4];
        let a_dst = a_row_local * 16u + (a_k_vec4 << 2u);
        tile_a[a_dst + 0u] = a_loaded.x;
        tile_a[a_dst + 1u] = a_loaded.y;
        tile_a[a_dst + 2u] = a_loaded.z;
        tile_a[a_dst + 3u] = a_loaded.w;

        tile_b[lid.y * 16u + lid.x] = b_mat[(k_base + lid.y) * n_vec4 + wg_col_vec4 + lid.x];
        workgroupBarrier();

        var t0 = vec4<f16>(0.0h);
        var t1 = vec4<f16>(0.0h);
        var t2 = vec4<f16>(0.0h);
        var t3 = vec4<f16>(0.0h);

        let a0_off = (r_base + 0u) * 16u;
        let a1_off = (r_base + 1u) * 16u;
        let a2_off = (r_base + 2u) * 16u;
        let a3_off = (r_base + 3u) * 16u;

        for (var k: u32 = 0u; k < 16u; k = k + 1u) {
            let bv = tile_b[k * 16u + lid.x];
            t0 = fma(vec4<f16>(tile_a[a0_off + k]), bv, t0);
            t1 = fma(vec4<f16>(tile_a[a1_off + k]), bv, t1);
            t2 = fma(vec4<f16>(tile_a[a2_off + k]), bv, t2);
            t3 = fma(vec4<f16>(tile_a[a3_off + k]), bv, t3);
        }

        acc0 = acc0 + vec4<f32>(t0);
        acc1 = acc1 + vec4<f32>(t1);
        acc2 = acc2 + vec4<f32>(t2);
        acc3 = acc3 + vec4<f32>(t3);
        workgroupBarrier();

        k_base = k_base + 16u;
    }

    c_mat[(wg_row + r_base + 0u) * n_vec4 + wg_col_vec4 + lid.x] = acc0;
    c_mat[(wg_row + r_base + 1u) * n_vec4 + wg_col_vec4 + lid.x] = acc1;
    c_mat[(wg_row + r_base + 2u) * n_vec4 + wg_col_vec4 + lid.x] = acc2;
    c_mat[(wg_row + r_base + 3u) * n_vec4 + wg_col_vec4 + lid.x] = acc3;
}
"#;

/// Fallback WGSL tiled 64x64 GEMM using packed FP16 storage + `unpack2x16float`/`pack2x16float`.
pub const FP16_GEMM_EMULATED_WGSL: &str = r#"
struct GemmParams {
    n: u32,
    _pad1: u32,
    _pad2: u32,
    _pad3: u32,
}

@group(0) @binding(0) var<uniform> params: GemmParams;
@group(0) @binding(1) var<storage, read> a_mat: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> b_mat: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> c_mat: array<vec4<f32>>;

var<workgroup> tile_a: array<f32, 1024>;
var<workgroup> tile_b: array<vec4<f32>, 256>;

fn round_vec4_f16(v: vec4<f32>) -> vec4<f32> {
    let lo = unpack2x16float(pack2x16float(v.xy));
    let hi = unpack2x16float(pack2x16float(v.zw));
    return vec4<f32>(lo.x, lo.y, hi.x, hi.y);
}

@compute @workgroup_size(16, 16, 1)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let n = params.n;
    let n_vec4 = n >> 2u;
    let wg_row = wg.y * 64u;
    let wg_col_vec4 = wg.x * 16u;

    let tid = lid.y * 16u + lid.x;
    let a_row_local = tid >> 2u;
    let a_k_vec4 = tid & 3u;
    let r_base = lid.y * 4u;

    var acc0 = vec4<f32>(0.0);
    var acc1 = vec4<f32>(0.0);
    var acc2 = vec4<f32>(0.0);
    var acc3 = vec4<f32>(0.0);

    var k_base: u32 = 0u;
    loop {
        if (k_base >= n) {
            break;
        }

        let a_packed = a_mat[(wg_row + a_row_local) * n_vec4 + (k_base >> 2u) + a_k_vec4];
        let a_lo = unpack2x16float(a_packed.x);
        let a_hi = unpack2x16float(a_packed.y);
        let a_dst = a_row_local * 16u + (a_k_vec4 << 2u);
        tile_a[a_dst + 0u] = a_lo.x;
        tile_a[a_dst + 1u] = a_lo.y;
        tile_a[a_dst + 2u] = a_hi.x;
        tile_a[a_dst + 3u] = a_hi.y;

        let b_packed = b_mat[(k_base + lid.y) * n_vec4 + wg_col_vec4 + lid.x];
        let b_lo = unpack2x16float(b_packed.x);
        let b_hi = unpack2x16float(b_packed.y);
        tile_b[lid.y * 16u + lid.x] = vec4<f32>(b_lo.x, b_lo.y, b_hi.x, b_hi.y);
        workgroupBarrier();

        var t0 = vec4<f32>(0.0);
        var t1 = vec4<f32>(0.0);
        var t2 = vec4<f32>(0.0);
        var t3 = vec4<f32>(0.0);

        let a0_off = (r_base + 0u) * 16u;
        let a1_off = (r_base + 1u) * 16u;
        let a2_off = (r_base + 2u) * 16u;
        let a3_off = (r_base + 3u) * 16u;

        for (var k: u32 = 0u; k < 16u; k = k + 1u) {
            let bv = tile_b[k * 16u + lid.x];
            t0 = fma(vec4<f32>(tile_a[a0_off + k]), bv, t0);
            t1 = fma(vec4<f32>(tile_a[a1_off + k]), bv, t1);
            t2 = fma(vec4<f32>(tile_a[a2_off + k]), bv, t2);
            t3 = fma(vec4<f32>(tile_a[a3_off + k]), bv, t3);
        }

        acc0 = acc0 + round_vec4_f16(t0);
        acc1 = acc1 + round_vec4_f16(t1);
        acc2 = acc2 + round_vec4_f16(t2);
        acc3 = acc3 + round_vec4_f16(t3);
        workgroupBarrier();

        k_base = k_base + 16u;
    }

    c_mat[(wg_row + r_base + 0u) * n_vec4 + wg_col_vec4 + lid.x] = acc0;
    c_mat[(wg_row + r_base + 1u) * n_vec4 + wg_col_vec4 + lid.x] = acc1;
    c_mat[(wg_row + r_base + 2u) * n_vec4 + wg_col_vec4 + lid.x] = acc2;
    c_mat[(wg_row + r_base + 3u) * n_vec4 + wg_col_vec4 + lid.x] = acc3;
}
"#;

/// VRAM bandwidth shaders: GPU-side initialization, Copy (`a = b`), and STREAM Triad (`a = b + q * c`).
pub const VRAM_BANDWIDTH_WGSL: &str = r#"
struct VramParams {
    len_vec4: u32,
    wg_x: u32,
    scalar: f32,
    _pad: u32,
}

@group(0) @binding(0) var<uniform> params: VramParams;
@group(0) @binding(1) var<storage, read_write> a: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> b: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> c: array<vec4<f32>>;

@compute @workgroup_size(256, 1, 1)
fn init_arrays(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let idx = (wg.y * params.wg_x + wg.x) * 256u + lid.x;
    if (idx < params.len_vec4) {
        a[idx] = vec4<f32>(0.0);
        b[idx] = vec4<f32>(1.5);
        c[idx] = vec4<f32>(2.5);
    }
}

@compute @workgroup_size(256, 1, 1)
fn copy_kernel(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let idx = (wg.y * params.wg_x + wg.x) * 256u + lid.x;
    if (idx < params.len_vec4) {
        a[idx] = b[idx];
    }
}

@compute @workgroup_size(256, 1, 1)
fn triad_kernel(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let idx = (wg.y * params.wg_x + wg.x) * 256u + lid.x;
    if (idx < params.len_vec4) {
        a[idx] = fma(vec4<f32>(params.scalar), c[idx], b[idx]);
    }
}
"#;

/// Frame pacing simulation Pass 1: particle/geometry physics update.
pub const FRAME_PARTICLE_WGSL: &str = r#"
struct FrameParams {
    frame_idx: u32,
    particle_count: u32,
    width: u32,
    height: u32,
    dt: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
}

@group(0) @binding(0) var<uniform> params: FrameParams;
@group(0) @binding(1) var<storage, read_write> pos: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> vel: array<vec4<f32>>;

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= params.particle_count) {
        return;
    }

    let p = pos[idx];
    let v = vel[idx];
    let dt = params.dt;

    // Smooth vortex + central gravity force without non-deterministic branching.
    let dist_sq = dot(p.xyz, p.xyz) + 0.25;
    let inv_dist = inverseSqrt(dist_sq);
    let grav = -p.xyz * (0.45 * inv_dist * inv_dist * inv_dist);
    let swirl = vec3<f32>(-p.y, p.x, 0.15 * sin(p.z + f32(params.frame_idx) * 0.015625)) * 0.18;

    let v_next = (v.xyz + (grav + swirl) * dt) * 0.996;
    let p_next = p.xyz + v_next * dt;
    let energy = clamp(0.4 + 0.5 * dot(v_next, v_next), 0.2, 2.0);

    pos[idx] = vec4<f32>(p_next, energy);
    vel[idx] = vec4<f32>(v_next, v.w);
}
"#;

/// Frame pacing simulation Pass 2: multi-light deferred shading + ACES tone mapping + checksum reduction.
pub const FRAME_SHADE_WGSL: &str = r#"
struct FrameParams {
    frame_idx: u32,
    particle_count: u32,
    width: u32,
    height: u32,
    dt: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
}

@group(0) @binding(0) var<uniform> params: FrameParams;
@group(0) @binding(1) var<storage, read> lights: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> wg_checksums: array<f32>;
@group(0) @binding(3) var<storage, read_write> sample_pixels: array<f32>;

var<workgroup> tile_luma: array<f32, 256>;

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let num = x * (2.51 * x + vec3<f32>(0.03));
    let den = x * (2.43 * x + vec3<f32>(0.59)) + vec3<f32>(0.14);
    return clamp(num / den, vec3<f32>(0.0), vec3<f32>(1.0));
}

@compute @workgroup_size(16, 16, 1)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(global_invocation_id) gid: vec3<u32>,
) {
    let w = params.width;
    let h = params.height;
    let lidx = lid.y * 16u + lid.x;

    var luma: f32 = 0.0;
    if (gid.x < w && gid.y < h) {
        let u = (f32(gid.x) + 0.5) / f32(w) * 2.0 - 1.0;
        let v = (f32(gid.y) + 0.5) / f32(h) * 2.0 - 1.0;
        let phase = f32(params.frame_idx) * 0.015625;

        let nx = 0.25 * sin(u * 6.0 + phase) + 0.12 * sin(u * 13.0 - v * 9.0 + phase * 1.5);
        let ny = 0.25 * cos(v * 6.0 - phase) + 0.12 * cos(v * 11.0 + u * 7.0 - phase * 1.3);
        let normal = normalize(vec3<f32>(nx, ny, 1.0));
        let surf_pos = vec3<f32>(u * 1.6, v * 0.9, 0.0);
        let view_dir = normalize(vec3<f32>(0.0, 0.0, 2.2) - surf_pos);
        let ndotv = max(dot(normal, view_dir), 0.05);
        let fresnel = pow(1.0 - ndotv, 3.0);

        var accum = vec3<f32>(0.04, 0.045, 0.055);
        for (var i: u32 = 0u; i < 64u; i = i + 1u) {
            let l = lights[i];
            let lpos = vec3<f32>(l.x, l.y, 0.65 + 0.25 * l.z);
            let to_light = lpos - surf_pos;
            let dist_sq = dot(to_light, to_light) + 0.12;
            let ldir = to_light * inverseSqrt(dist_sq);
            let ndotl = max(dot(normal, ldir), 0.0);
            let half_v = normalize(ldir + view_dir);
            let ndoth = max(dot(normal, half_v), 0.0);
            let spec_broad = pow(ndoth, 16.0);
            let spec_sharp = pow(ndoth, 64.0);

            let fi = f32(i);
            let tint = vec3<f32>(
                0.6 + 0.4 * sin(fi * 0.7),
                0.6 + 0.4 * cos(fi * 0.9),
                0.7 + 0.3 * sin(fi * 1.3 + 1.0),
            );
            let atten = l.w / dist_sq;
            let brdf = ndotl * 0.70 + spec_broad * (0.35 + 0.25 * fresnel) + spec_sharp * 0.30;
            accum = accum + tint * (brdf * atten);
        }

        let mapped = aces_tonemap(accum);
        let vig = clamp(1.0 - 0.18 * (u * u + v * v), 0.5, 1.0);
        let final_rgb = mapped * vig;
        luma = dot(final_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));

        // Record 4 deterministic sample pixels for exact CPU verification.
        if (gid.x == 0u && gid.y == 0u) {
            sample_pixels[0] = luma;
        } else if (gid.x == (w >> 1u) && gid.y == (h >> 1u)) {
            sample_pixels[1] = luma;
        } else if (gid.x == (w - 1u) && gid.y == 0u) {
            sample_pixels[2] = luma;
        } else if (gid.x == (w - 1u) && gid.y == (h - 1u)) {
            sample_pixels[3] = luma;
        }
    }

    tile_luma[lidx] = luma;
    workgroupBarrier();

    var stride: u32 = 128u;
    loop {
        if (lidx < stride) {
            tile_luma[lidx] = tile_luma[lidx] + tile_luma[lidx + stride];
        }
        workgroupBarrier();
        if (stride == 1u) {
            break;
        }
        stride = stride >> 1u;
    }

    if (lidx == 0u) {
        let wg_x = (w + 15u) >> 4u;
        let wg_id = wg.y * wg_x + wg.x;
        wg_checksums[wg_id] = wg_checksums[wg_id] + tile_luma[0];
    }
}
"#;

/// Converts a finite normal `f32` value into IEEE 754 binary16 bits (matching WGSL `f16` / `pack2x16float`).
pub fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;

    if exp == 255 {
        return sign | 0x7C00 | if frac != 0 { 0x0200 } else { 0 };
    }

    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7C00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let mant = (frac | 0x0080_0000) >> (14 - half_exp);
        let rounded = (mant + 1) >> 1;
        return sign | (rounded as u16);
    }

    let mant = frac + 0x0000_0FFF + ((frac >> 13) & 1);
    if (mant & 0x0080_0000) != 0 {
        return sign | (((half_exp + 1) as u16) << 10);
    }
    sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
}

/// Decodes IEEE 754 binary16 bits into `f32` (for tests and reference math).
pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1F);
    let frac = u32::from(bits & 0x03FF);

    let out_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut m = frac;
            let mut e: i32 = -14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(out_bits)
}

/// Packs two `f32` values into a WGSL-compatible `pack2x16float` `u32` word.
pub fn pack2x16float_host(a: f32, b: f32) -> u32 {
    u32::from(f32_to_f16_bits(a)) | (u32::from(f32_to_f16_bits(b)) << 16)
}

/// Analytical expected sum for a single workgroup `wg_id` in `FP32_COMPUTE_WGSL`.
pub fn expected_fp32_workgroup_sum(alpha: f32, rounds: u32, wg_id: u32) -> f64 {
    let total_steps = (rounds as i32) * 4;
    let pow_alpha = f64::from(alpha).powi(total_steps);
    let wg_offset = f64::from(wg_id & 7) * 0.0078125;

    let mut total = 0.0_f64;
    for lid in 0..256_u32 {
        let base = f64::from(lid & 63) * 0.0078125 + wg_offset;
        // 8 accumulators * 4 lanes = 32 floats; mean lane offset = 0.796875, mean acc offset = 0.0546875.
        let sum_a0 = 32.0 * (0.8515625 + base);
        total += 32.0 + (sum_a0 - 32.0) * pow_alpha;
    }
    total
}

/// Frame time distribution statistics computed from per-frame durations (ms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePacingStats {
    pub avg_fps: f64,
    pub one_percent_low_fps: f64,
    pub point_one_percent_low_fps: f64,
    pub avg_frame_ms: f64,
    pub p50_frame_ms: f64,
    pub p90_frame_ms: f64,
    pub p95_frame_ms: f64,
    pub p99_frame_ms: f64,
    pub p999_frame_ms: f64,
}

/// Pure function computing Avg FPS, 1% Low FPS, 0.1% Low FPS, and frame-time percentiles (ms).
pub fn compute_frame_pacing_stats(frame_times_ms: &[f64]) -> Option<FramePacingStats> {
    let mut sorted: Vec<f64> = frame_times_ms
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let avg_frame_ms = sorted.iter().sum::<f64>() / (n as f64);
    let avg_fps = 1000.0 / avg_frame_ms;

    let tail_1pct_count = ((n as f64) * 0.01).ceil().max(1.0) as usize;
    let tail_1pct = &sorted[n.saturating_sub(tail_1pct_count)..];
    let avg_1pct_ms = tail_1pct.iter().sum::<f64>() / (tail_1pct.len() as f64);
    let one_percent_low_fps = 1000.0 / avg_1pct_ms;

    let tail_01pct_count = ((n as f64) * 0.001).ceil().max(1.0) as usize;
    let tail_01pct = &sorted[n.saturating_sub(tail_01pct_count)..];
    let avg_01pct_ms = tail_01pct.iter().sum::<f64>() / (tail_01pct.len() as f64);
    let point_one_percent_low_fps = 1000.0 / avg_01pct_ms;

    Some(FramePacingStats {
        avg_fps,
        one_percent_low_fps,
        point_one_percent_low_fps,
        avg_frame_ms,
        p50_frame_ms: percentile_ms(&sorted, 0.50),
        p90_frame_ms: percentile_ms(&sorted, 0.90),
        p95_frame_ms: percentile_ms(&sorted, 0.95),
        p99_frame_ms: percentile_ms(&sorted, 0.99),
        p999_frame_ms: percentile_ms(&sorted, 0.999),
    })
}

fn percentile_ms(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let idx = ((n as f64 - 1.0) * p).round().clamp(0.0, (n - 1) as f64) as usize;
    sorted[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_roundtrip_is_exact_for_dyadic_gemm_values() {
        for &v in &[-0.75_f32, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.5, -9.0] {
            let bits = f32_to_f16_bits(v);
            let back = f16_bits_to_f32(bits);
            assert_eq!(back, v, "expected exact binary16 roundtrip for {v}");
        }
        let packed = pack2x16float_host(-0.75, 0.5);
        assert_eq!(f16_bits_to_f32((packed & 0xFFFF) as u16), -0.75);
        assert_eq!(f16_bits_to_f32((packed >> 16) as u16), 0.5);
    }

    #[test]
    fn fp32_analytical_sum_matches_direct_f32_fma_simulation() {
        let alpha: f32 = -1023.0 / 1024.0;
        let beta: f32 = 2047.0 / 1024.0;
        let rounds: u32 = 512; // 2048 FMAs per accumulator
        for wg_id in 0..8_u32 {
            let mut sim_sum = 0.0_f64;
            let wg_off = (wg_id & 7) as f32 * 0.0078125;
            for lid in 0..256_u32 {
                let base = (lid & 63) as f32 * 0.0078125 + wg_off;
                let lanes = [0.75 + base, 0.78125 + base, 0.8125 + base, 0.84375 + base];
                for acc_idx in 0..8_u32 {
                    let acc_off = (acc_idx as f32) * 0.015625;
                    for &lane_init in &lanes {
                        let mut x = lane_init + acc_off;
                        for _ in 0..(rounds * 4) {
                            x = x.mul_add(alpha, beta);
                        }
                        sim_sum += f64::from(x);
                    }
                }
            }
            let expected = expected_fp32_workgroup_sum(alpha, rounds, wg_id);
            let rel_err = (sim_sum - expected).abs() / expected.abs();
            assert!(
                rel_err < 5e-6,
                "wg={wg_id}: sim={sim_sum}, expected={expected}, rel_err={rel_err:.2e}"
            );
        }
    }

    #[test]
    fn compute_frame_pacing_stats_calculates_avg_lows_and_percentiles() {
        // 1000 frames: 985 frames at 5.0 ms, 13 frames at 10.0 ms, 2 spikes at 20.0 ms.
        let mut frames = vec![5.0_f64; 985];
        frames.extend(std::iter::repeat_n(10.0_f64, 13));
        frames.extend(std::iter::repeat_n(20.0_f64, 2));

        let stats = compute_frame_pacing_stats(&frames).expect("valid frame stats");
        // Avg frame time = (985*5 + 13*10 + 2*20) / 1000 = 5.095 ms.
        assert!((stats.avg_frame_ms - 5.095).abs() < 1e-9);
        assert!((stats.avg_fps - (1000.0 / 5.095)).abs() < 1e-9);

        // Slowest 1% (10 frames) = 8x 10.0 ms + 2x 20.0 ms -> avg 12.0 ms.
        assert!((stats.one_percent_low_fps - (1000.0 / 12.0)).abs() < 1e-9);
        // Slowest 0.1% (1 frame) = 20.0 ms -> 50.0 FPS.
        assert!((stats.point_one_percent_low_fps - 50.0).abs() < 1e-9);

        // Percentiles: idx 499, 899, 949 -> 5.0; idx 989 -> 10.0; idx 998 -> 20.0.
        assert!((stats.p50_frame_ms - 5.0).abs() < 1e-9);
        assert!((stats.p90_frame_ms - 5.0).abs() < 1e-9);
        assert!((stats.p95_frame_ms - 5.0).abs() < 1e-9);
        assert!((stats.p99_frame_ms - 10.0).abs() < 1e-9);
        assert!((stats.p999_frame_ms - 20.0).abs() < 1e-9);

        // Ordering invariant.
        assert!(stats.avg_fps >= stats.one_percent_low_fps);
        assert!(stats.one_percent_low_fps >= stats.point_one_percent_low_fps);
        assert!(compute_frame_pacing_stats(&[]).is_none());
    }
}
