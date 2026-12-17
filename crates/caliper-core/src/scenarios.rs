use crate::model::{ScenarioId, Subsystem};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioWorkloadWeight {
    pub workload_id: String,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioProfile {
    pub id: ScenarioId,
    pub name: String,
    pub title_zh: String,
    pub description: String,
    pub focus_subsystems: Vec<Subsystem>,
    pub workloads: Vec<ScenarioWorkloadWeight>,
    pub default_iterations: usize,
    pub cooldown_ms: u64,
}

pub fn builtin_scenarios() -> Vec<ScenarioProfile> {
    vec![
        // Gaming (sum = 1.00):
        // Emphasizes GPU frame pacing (25%) + shader compute (20%) = 45% GPU,
        // single-core boost (25%) + cache/RAM latency (20%) = 45% CPU/Mem responsiveness,
        // and Q1T1 random 4K asset loading (10%) = 10% Storage.
        ScenarioProfile {
            id: ScenarioId::Gaming,
            name: "Gaming".to_string(),
            title_zh: "游戏性能".to_string(),
            description: "覆盖单/少核响应、缓存与内存低延迟、GPU FP32 着色算力与多帧渲染节奏（Avg FPS / 1% Low / P99）及 SSD 随机 4K 资产加载。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.scalar_boost.v1".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "mem.cache_latency_ladder.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "gpu.fp32_compute.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "gpu.frame_pacing_sim.v1".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "storage.rnd4k_q1t1.v1".into(), weight: 0.10 },
            ],
            default_iterations: 3,
            cooldown_ms: 500,
        },
        // Video Rendering & Content Creation (sum = 1.00):
        // Balances CPU multi-core encode/render/FFT (20% + 20% + 10% = 50% CPU),
        // GPU compute effects/color pipeline (20% GPU),
        // sustained memory stream bandwidth (15% Memory), and 4K/8K sequential 1M scratch I/O (15% Storage).
        ScenarioProfile {
            id: ScenarioId::VideoRendering,
            name: "Video Rendering".to_string(),
            title_zh: "视频渲染与内容创作".to_string(),
            description: "模拟全核压缩编码与哈希混合吞吐、持续渲染/频域滤波、大内存流带宽、GPU FP32 滤镜计算与 4K/8K 顺序 1M 磁盘读写。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.compression_mix.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "cpu.fft_fp64_mt.v1".into(), weight: 0.10 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "gpu.fp32_compute.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "storage.seq1m_q8t1.v1".into(), weight: 0.15 },
            ],
            default_iterations: 3,
            cooldown_ms: 1000,
        },
        // Scientific Computing & Parallel Simulation (sum = 1.00):
        // Dedicated CPU+Memory HPC suite: FP64 SIMD DGEMM (30%) + complex FFT (20%) + thread scaling (20%) = 70% CPU,
        // paired with STREAM Triad bandwidth (20%) + cache/DRAM latency ladder (10%) = 30% Memory.
        ScenarioProfile {
            id: ScenarioId::ScientificComputing,
            name: "Scientific Computing".to_string(),
            title_zh: "科学计算与并行仿真".to_string(),
            description: "聚焦双精度 FP64 SIMD 矩阵算力与批量 FFT + 确定性残差校验（防静默算错）、多核并行扩展、缓存延迟阶梯与持续主存带宽。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.30 },
                ScenarioWorkloadWeight { workload_id: "cpu.fft_fp64_mt.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "cpu.thread_scaling.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "mem.cache_latency_ladder.v1".into(), weight: 0.10 },
            ],
            default_iterations: 3,
            cooldown_ms: 1000,
        },
        // Deep Learning & Local AI (sum = 1.00):
        // Prioritizes GPU Prefill FP16 GEMM (25%) + GPU VRAM Q4 Decode (25%) + VRAM bandwidth (15%) + PCIe transfer (10%) = 75% GPU,
        // plus CPU RAM Q4 Decode offload (15% Memory) and high-QD DataLoader random 4K reads (10% Storage).
        ScenarioProfile {
            id: ScenarioId::DeepLearning,
            name: "Deep Learning & Local AI".to_string(),
            title_zh: "深度学习与本地大模型".to_string(),
            description: "覆盖 GPU FP16 分块矩阵算力（Prefill 模拟）、8B Q4_0 GPU 显存与 CPU 主存 LLM Decode（tok/s）、显存与 PCIe 双向带宽及多线程数据集随机 4K DataLoader 吞吐。".to_string(),
            focus_subsystems: vec![Subsystem::Gpu, Subsystem::Memory, Subsystem::Cpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "gpu.fp16_gemm.v1".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "llm.decode_q4_gpu.v1".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "llm.decode_q4_cpu.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "gpu.vram_bandwidth.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "gpu.pcie_transfer.v1".into(), weight: 0.10 },
                ScenarioWorkloadWeight { workload_id: "storage.rnd4k_q32t16.v1".into(), weight: 0.10 },
            ],
            default_iterations: 3,
            cooldown_ms: 1000,
        },
        // Overclock & Thermal Tuning (sum = 1.00):
        // Balanced A/B/C tuning regression suite:
        // CPU single-core boost (15%) + verified FP64 GEMM (20%) + verified FFT (15%) = 50% CPU,
        // Memory STREAM bandwidth (15%) + latency ladder (10%) = 25% Memory (EXPO/timings sensitive),
        // GPU FP32 compute (15%) + VRAM bandwidth (10%) = 25% GPU.
        ScenarioProfile {
            id: ScenarioId::OverclockTuning,
            name: "Overclock & Tuning".to_string(),
            title_zh: "超频与散热调优对比".to_string(),
            description: "专为 BIOS / EXPO / PBO 负压 / GPU 超频与散热改造前后 A/B/C 多批次对比设计，覆盖单核、SIMD 矩阵与 FFT 残差校验、内存带宽与延迟阶梯、GPU FP32 算力与显存带宽。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.scalar_boost.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "cpu.fft_fp64_mt.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "mem.cache_latency_ladder.v1".into(), weight: 0.10 },
                ScenarioWorkloadWeight { workload_id: "gpu.fp32_compute.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "gpu.vram_bandwidth.v1".into(), weight: 0.10 },
            ],
            default_iterations: 3,
            cooldown_ms: 500,
        },
    ]
}

pub fn find_scenario(id: ScenarioId) -> Option<ScenarioProfile> {
    builtin_scenarios().into_iter().find(|s| s.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_scenario_weights_sum_to_one() {
        for profile in builtin_scenarios() {
            let sum: f64 = profile.workloads.iter().map(|w| w.weight).sum();
            assert!(
                (sum - 1.0).abs() < 1e-9,
                "scenario {} weights sum to {sum}, expected 1.0",
                profile.id.as_str()
            );
        }
    }
}
