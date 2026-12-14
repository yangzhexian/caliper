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
        ScenarioProfile {
            id: ScenarioId::Gaming,
            name: "Gaming".to_string(),
            title_zh: "游戏性能".to_string(),
            description: "关注单/少核响应、缓存与内存低延迟及 SSD 随机 4K 资产加载，后续扩展 GPU 帧时间（1% Low）。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.scalar_boost.v1".into(), weight: 0.35 },
                ScenarioWorkloadWeight { workload_id: "mem.cache_latency_ladder.v1".into(), weight: 0.30 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "storage.rnd4k_q1t1.v1".into(), weight: 0.15 },
            ],
            default_iterations: 3,
            cooldown_ms: 500,
        },
        ScenarioProfile {
            id: ScenarioId::VideoRendering,
            name: "Video Rendering".to_string(),
            title_zh: "视频渲染与内容创作".to_string(),
            description: "模拟全核压缩编码与哈希混合吞吐、持续渲染/频域滤波、大内存流带宽与 4K/8K 顺序 1M 磁盘读写，后续扩展 GPU 滤镜计算。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.compression_mix.v1".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "cpu.fft_fp64_mt.v1".into(), weight: 0.15 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "storage.seq1m_q8t1.v1".into(), weight: 0.15 },
            ],
            default_iterations: 3,
            cooldown_ms: 1000,
        },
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
        ScenarioProfile {
            id: ScenarioId::DeepLearning,
            name: "Deep Learning & Local AI".to_string(),
            title_zh: "深度学习与本地大模型".to_string(),
            description: "覆盖矩阵乘算力（Prefill 模拟）、主存带宽受限阶段（Decode 模拟）及多线程数据集随机 4K DataLoader 吞吐，后续接入 wgpu FP16 与显存/PCIe 基准。".to_string(),
            focus_subsystems: vec![Subsystem::Gpu, Subsystem::Memory, Subsystem::Cpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.40 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.40 },
                ScenarioWorkloadWeight { workload_id: "storage.rnd4k_q32t16.v1".into(), weight: 0.20 },
            ],
            default_iterations: 3,
            cooldown_ms: 1000,
        },
        ScenarioProfile {
            id: ScenarioId::OverclockTuning,
            name: "Overclock & Tuning".to_string(),
            title_zh: "超频与散热调优对比".to_string(),
            description: "专为 BIOS / EXPO / PBO 负压 / 换硅脂前后 A/B/C 多批次对比设计，全覆盖单核、SIMD 矩阵与 FFT 残差校验、内存带宽与多级缓存延迟阶梯。".to_string(),
            focus_subsystems: vec![Subsystem::Cpu, Subsystem::Memory, Subsystem::Gpu, Subsystem::Storage],
            workloads: vec![
                ScenarioWorkloadWeight { workload_id: "cpu.scalar_boost.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "cpu.fp64_gemm_mt.v2".into(), weight: 0.25 },
                ScenarioWorkloadWeight { workload_id: "cpu.fft_fp64_mt.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "mem.stream_triad.v1".into(), weight: 0.20 },
                ScenarioWorkloadWeight { workload_id: "mem.cache_latency_ladder.v1".into(), weight: 0.15 },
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
