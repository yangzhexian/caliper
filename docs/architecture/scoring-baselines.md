# Caliper 公开参照基线与评分体系规范（`caliper-ref-2026-v1`）

本文档公开 **Caliper** 全部 22 项内置工作负载（20 项活跃 + 2 项历史兼容）的归一化参照基线、五大场景的加权几何均值评分公式与权重表，以及跨基线版本演进时的历史批次一致性保护机制。所有代码真值集中定义于 [`crates/caliper-core/src/baselines.rs`](../../crates/caliper-core/src/baselines.rs)，可通过 `caliper-cli baselines` 实时核对。

---

## 1. 参照硬件规格假设（单项目 `1000 pts` 锚点）

- **当前基线版本**：`caliper-ref-2026-v1`
- **锚点语义**：在以下 **2026 主流桌面参考机** 上运行任意单项活跃工作负载，其正常模式（非 `--quick`）的稳态物理测量值对应 **`1000 pts`**：

| 子系统 | 参照平台规格（`= 1000 pts`） | 说明 |
| :--- | :--- | :--- |
| **CPU** | 主流 **8C/16T** x86_64 AVX2+FMA 桌面处理器（约 5.0 GHz 加速频率，如 Ryzen 7 7700 / Core i5-14600K 级别） | 单核与多核分别独立锚定；16C/32T AVX-512 旗舰处理器多核通常落于 `2200–2800 pts` |
| **Memory** | **双通道 DDR5-5600 CL36** 桌面内存（理论峰值 89.6 GB/s） | JEDEC DDR5-4800 通常落于 `840–900 pts`；EXPO DDR5-6000 紧时序通常落于 `1080–1180 pts` |
| **GPU** | 主流 **200W 级独显**（约 22 TFLOP/s FP32、约 400 GB/s 持续显存 Triad 带宽、PCIe 4.0 x16，如 RTX 4060 Ti / RTX 4070 / RX 7700 XT 级别） | 中高端新架构独显（如 RTX 5070）全系 6 项 GPU 负载比例协调地落于 `1380–1450 pts` |
| **Storage** | 主流 **PCIe 4.0 x4 NVMe TLC SSD**（Windows 无缓存 Direct I/O 实测） | 旗舰 PCIe 5.0 NVMe 顺序与高队列吞吐约 `1700–2200 pts`，Q1T1 物理延迟约 `1150–1250 pts` |

---

## 2. 评分归一化与综合分数学模型

### 2.1 单项归一化分数（`normalized_score`）

记某项工作负载的代表性原始物理测量值为 $V = \text{summary.primary()}$（迭代数 $N \ge 5$ 时取去首尾均值 Trimmed Mean，$N < 5$ 时取中位数 Median），对应注册表中的参照值为 $R > 0$：

- **越大越好（`HigherIsBetter`）**：带宽、GFLOP/s、IOPS、FPS、tok/s、单核分

$$
S = \frac{V}{R} \times 1000
$$

- **越小越好（`LowerIsBetter`）**：内存/缓存延迟（ns）、耗时（s）

$$
S = \frac{R}{V} \times 1000
$$

> 若 $V \le 0$ 或非有限值（例如无可用 GPU 时跳过执行），归一化分记为 `0.0`，不参与综合分几何均值计算。

### 2.2 场景综合分（加权几何均值，`composite_score`）

对于包含 $k$ 项有效正向得分 $S_i > 0$ 与对应正权重 $w_i > 0$（归一化后 $\sum w_i = 1$）的场景或自定义预设，综合分定义为**加权几何均值（Weighted Geometric Mean）**：

$$
S_{\text{composite}} = \exp\left(\frac{\sum_{i=1}^{k} w_i \ln S_i}{\sum_{i=1}^{k} w_i}\right) = \prod_{i=1}^{k} S_i^{\,\frac{w_i}{\sum w_j}}
$$

**选用几何均值的科学依据**：
1. **量纲无关与尺度不变**：无论某子项单位是 `ns`、`GB/s`、`GFLOP/s` 还是 `IOPS`，任意子项提升 $+10\%$ 对综合分的边际贡献严格等于 $1.10^{w_i} - 1$，不会被单个绝对值偏大的子项绑架。
2. **短板惩罚公平**：与算术均值不同，某一子系统严重偏弱无法被另一子系统的超高分完全掩盖。

---

## 3. 全部 22 项内置工作负载参照基线表

> **重要声明**：本次 `caliper-ref-2026-v1` 校准**零修改**任何工作负载的底层物理计算逻辑与原始输出单位（`GFLOP/s`、`GB/s`、`ns`、`tok/s`、`FPS`、`MB/s`、`IOPS` 保持 100% 不变），仅校准 `1000 pts` 参照锚点以消除跨子系统比例失衡。

### 3.1 活跃工作负载（20 项）

| Workload ID | 子系统 | 单位 | 方向 | `caliper-ref-2026-v1` 参照值 | 校准前旧值 | 依据与物理说明 |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `cpu.scalar_boost.v1` | CPU | `pts` | High | **850.0** | 1000.0 | 主流 ~5.0 GHz 桌面单核标量 ALU+FMA 依赖链（~266M rounds/s） |
| `cpu.fp64_gemm_mt.v2` | CPU | `GFLOP/s` | High | **450.0** | 300.0 | 8C/16T AVX2+FMA 分块双精度 DGEMM 持续吞吐（16C AVX-512 旗舰约 2.7×） |
| `cpu.fft_fp64_mt.v1` | CPU | `GFLOP/s` | High | **60.0** | 100.0 | 8C/16T AVX2+FMA 64K 复数 Radix-2 FFT/IFFT（受缓存/带宽约束，修正旧值偏高） |
| `cpu.thread_scaling.v1` | CPU | `GFLOP/s` | High | **700.0** | 300.0 | 8C/16T AVX2+FMA 峰值线程正交 2D 旋转扫描（消除旧值 300 导致的 5000+ 虚高） |
| `cpu.compression_mix.v1` | CPU | `MB/s` | High | **11500** | 8000 | 8C/16T 多线程 LZ4 压缩 + 整数哈希 + 往返校验吞吐 |
| `cpu.thermal_soak.v1` | CPU | `MB/s` | High | **11000** | 8000 | 8C/16T 长时热稳态压缩 + 哈希吞吐（较短时峰值留约 4% 稳态余量） |
| `mem.stream_triad.v1` | Memory | `GB/s` | High | **46.0** | 50.0 | 双通道 DDR5-5600 持续 STREAM Triad（含 x86 写分配实际内存流量） |
| `mem.cache_latency_ladder.v1` | Memory | `ns` | Low | **88.0** | 75.0 | 双通道 DDR5-5600 CL36 256 MiB Sattolo 随机指针追逐（含 TLB/页表遍历开销） |
| `llm.decode_q4_cpu.v1` | Memory | `tok/s` | High | **13.0** | 10.0 | 双通道 DDR5-5600 只读 8B Q4_0 GEMV（约 59 GB/s ÷ 4.52 GB ≈ 13 tok/s） |
| `gpu.fp32_compute.v1` | GPU | `GFLOP/s` | High | **22000** | 15000 | 主流 200W 独显 WGSL FP32 FMA 着色计算吞吐（约 22 TFLOP/s） |
| `gpu.fp16_gemm.v1` | GPU | `GFLOP/s` | High | **9500** | 12000 | 主流 200W 独显共享内存分块 WGSL FP16 GEMM（通用着色器 ALU 路径） |
| `gpu.vram_bandwidth.v1` | GPU | `GB/s` | High | **400.0** | 400.0 | 主流 200W 独显大缓冲 VRAM STREAM Triad 持续显存带宽 |
| `gpu.pcie_transfer.v1` | GPU | `GB/s` | High | **24.0** | 24.0 | PCIe 4.0 x16 Host↔Device 暂存缓冲双向平均传输带宽 |
| `gpu.frame_pacing_sim.v1` | GPU | `FPS` | High | **900.0** | 180.0 | 主流 200W 独显 1080p 64 光源计算帧节奏模拟（约 1.11 ms/帧，彻底消除旧值 180 FPS 虚高） |
| `llm.decode_q4_gpu.v1` | GPU | `tok/s` | High | **88.0** | 100.0 | 主流 200W 独显 8B Q4_0 VRAM Decode GEMV（约 400 GB/s ÷ 4.52 GB ≈ 88 tok/s） |
| `storage.seq1m_q8t1.v1` | Storage | `MB/s` | High | **6000** | 3500 | 主流 PCIe 4.0 x4 NVMe SSD 无缓存 Direct I/O 顺序 1M Q8T1 读取 |
| `storage.seq1m_q1t1.v1` | Storage | `MB/s` | High | **3200** | 2000 | 主流 PCIe 4.0 x4 NVMe SSD 无缓存 Direct I/O 顺序 1M Q1T1 读取 |
| `storage.rnd4k_q32t16.v1` | Storage | `IOPS` | High | **400000** | 250000 | 主流 PCIe 4.0 x4 NVMe SSD 高并发随机 4K Q32T16 Direct I/O 读取 |
| `storage.rnd4k_q1t1.v1` | Storage | `IOPS` | High | **14000** | 18000 | 主流 PCIe 4.0 x4 NVMe SSD 同步低延迟随机 4K Q1T1 Direct I/O 读取（~71 μs） |
| `storage.mixed_70r30w_4k.v1` | Storage | `IOPS` | High | **180000** | 120000 | 主流 PCIe 4.0 x4 NVMe SSD 70R/30W 混合随机 4K Q8T4 Direct I/O 总 IOPS |

### 3.2 历史兼容工作负载（2 项，保持不变）

| Workload ID | 子系统 | 单位 | 方向 | 参照值 | 说明 |
| :--- | :---: | :---: | :---: | :---: | :--- |
| `cpu.fp64_gemm_mt.v1` | CPU | `GFLOP/s` | High | **120.0** | M0 标量循环版 FP64 GEMM，仅保留用于历史批次兼容，不参与任何活跃场景 |
| `mem.pointer_chase_latency.v1` | Memory | `ns` | Low | **75.0** | M0 单缓冲随机指针追逐内核，仅保留用于历史批次兼容，不参与任何活跃场景 |

---

## 4. 五大内置场景权重表与设计依据

所有内置场景的权重和严格等于 `1.00`（由 `caliper-core` 单元测试 `builtin_scenario_weights_sum_to_one` 强制守护）：

| 场景 ID | 中文名称 | 负载构成与权重分配 | 子系统权重汇总与设计依据 |
| :--- | :--- | :--- | :--- |
| `gaming` | 游戏性能 | `cpu.scalar_boost.v1` (25%)<br>`mem.cache_latency_ladder.v1` (20%)<br>`gpu.fp32_compute.v1` (20%)<br>`gpu.frame_pacing_sim.v1` (25%)<br>`storage.rnd4k_q1t1.v1` (10%) | **GPU 45% + CPU 25% + Memory 20% + Storage 10%**<br>贴合实际游戏瓶颈：帧节奏与着色算力为主导，单核响应与低内存延迟决定 1% Low，Q1T1 决定贴图/关卡加载。 |
| `video_rendering` | 视频渲染与内容创作 | `cpu.compression_mix.v1` (20%)<br>`cpu.fp64_gemm_mt.v2` (20%)<br>`cpu.fft_fp64_mt.v1` (10%)<br>`mem.stream_triad.v1` (15%)<br>`gpu.fp32_compute.v1` (20%)<br>`storage.seq1m_q8t1.v1` (15%) | **CPU 50% + GPU 20% + Memory 15% + Storage 15%**<br>覆盖全核编解码/特效渲染、GPU 滤镜加速、大帧缓冲内存带宽与 4K/8K ProRes/RAW 顺序大文件读写。 |
| `scientific_computing` | 科学计算与并行仿真 | `cpu.fp64_gemm_mt.v2` (30%)<br>`cpu.fft_fp64_mt.v1` (20%)<br>`cpu.thread_scaling.v1` (20%)<br>`mem.stream_triad.v1` (20%)<br>`mem.cache_latency_ladder.v1` (10%) | **CPU 70% + Memory 30%**<br>专注 HPC 双精度 SIMD 算力、频域求解、多核/双 CCD 扩展效率与持续主存带宽（全项附带残差确定性自检）。 |
| `deep_learning` | 深度学习与本地大模型 | `gpu.fp16_gemm.v1` (25%)<br>`llm.decode_q4_gpu.v1` (25%)<br>`llm.decode_q4_cpu.v1` (15%)<br>`gpu.vram_bandwidth.v1` (15%)<br>`gpu.pcie_transfer.v1` (10%)<br>`storage.rnd4k_q32t16.v1` (10%) | **GPU 75% + Memory 15% + Storage 10%**<br>精准拆解 AI 双瓶颈：Prefill 算力（FP16 GEMM）+ GPU/CPU Decode 带宽（8B Q4 `tok/s`）+ 显存/PCIe 传输 + DataLoader 高并发读取。 |
| `overclock_tuning` | 超频与散热调优对比 | `cpu.scalar_boost.v1` (15%)<br>`cpu.fp64_gemm_mt.v2` (20%)<br>`cpu.fft_fp64_mt.v1` (15%)<br>`mem.stream_triad.v1` (15%)<br>`mem.cache_latency_ladder.v1` (10%)<br>`gpu.fp32_compute.v1` (15%)<br>`gpu.vram_bandwidth.v1` (10%) | **CPU 50% + Memory 25% + GPU 25%**<br>直击 BIOS / PBO CO 负压 / EXPO 时序 / 散热改造 A/B 对比，兼顾单核冲频、全核残差验稳、内存带宽/延迟与 GPU 算力显存。 |

---

## 5. 跨基线版本演进与历史批次对比保护规则

1. **只增不改算力口径**：
   - 若仅调整参照基线值（`reference_value`），须递增 `BASELINE_VERSION`（例如未来演进为 `caliper-ref-2027-v1`）；严禁修改已有 `workload_id` 的物理测量公式。
   - 若确需更改某个内核的物理计算口径，必须同步升级其 `workload_id` 后缀（例如 `.v1` → `.v2`），并将旧版标记为 `is_legacy = true` 保留其历史参照值。
2. **新批次自动落盘基线版本**：
   - 自 WP-501 起，所有由 `caliper-workloads` 产出的 `BenchmarkBatch` 自动写入 `baseline_version: Some("caliper-ref-2026-v1")`；M0–M4 历史批次反序列化后该字段为 `None`（100% 向后兼容 Schema v1）。
3. **跨基线对比防虚假 Delta 护航（`compare_batches`）**：
   - 当参与 `compare_batches` 的多个批次存在不一致的 `baseline_version`（包括旧批次 `None` 与新版 `Some("caliper-ref-2026-v1")` 混比）时：
     - 对比引擎自动向 `ComparisonReport.warnings` 写入一条明确告警，提示存在基线版本差异；
     - 本次对比报告中所有单项 `normalized_score`、`Perf/Watt` 及 `composite_deltas` 均直接基于落盘原始物理值 `summary.primary()` 按当前 `BASELINE_VERSION` 统一重算（不修改磁盘上的历史 JSON 文件）；
     - 由此保证同一硬件在升级前后实测的旧批次与新批次，单项 Delta、能效比 Delta 与综合分 Delta 严格为 **`0.0%`**，彻底杜绝基线校准造成的虚假涨跌。
