# 主流性能测试平台测试方法深度调研与 Caliper 基准设计参考

> 本文档为 **Caliper** 性能调优与多批次对比工具的核心研究基线，系统调研业界主流 12+ 性能测试平台的工作负载原语、防作弊/防失真机制、统计聚合方法、遥测关联策略及 [Ray-lea/Argus](https://github.com/Ray-lea/Argus) 的现代 Windows 原生应用工程架构。

---

## 1. 主流性能测试平台横向调研矩阵

| 平台 | 核心目标域 | 核心工作负载原语 | 主指标与评分模型 | 关键工程亮点与对 Caliper 的启示 |
| :--- | :--- | :--- | :--- | :--- |
| **Cinebench 2024 / R23** | CPU / GPU 3D 内容渲染 | 基于 Redshift 的生产级复杂场景光线追踪与着色渲染（单核、多核、10 分钟热稳态循环） | 归一化分数（pts）、MP Ratio（多核/单核加速比） | 10 分钟循环强制暴露水冷蓄热与功耗墙衰减；Caliper 需区分 **短时峰值（Burst）** 与 **持续稳态（Sustained）**。 |
| **Geekbench 6** | 跨平台日常与异构计算 | 真实应用代码片段：LZ4/ZSTD 压缩、Dijkstra 导航、HTML5/PDF 解析、图像 ML、代码编译 | 以参照机（i7-12700 = 2500）做几何均值加权归一化 | **几何均值（Geometric Mean）** 对跨量纲子项合成最公平，不会因某单一高分项扭曲总分。 |
| **3DMark (Steel Nomad / Time Spy / CPU Profile)** | 游戏图形与多线程扩展 | DX12/Vulkan 实时光栅、体积雾、后处理、粒子物理；CPU Profile 分 1/2/4/8/16/Max 线程独立测试 | FPS、综合分、压力测试帧率稳定性（≥97% 通过） | **阶梯线程扩展测试（1→2→4→8→16→Max）** 能直接暴露双 CCD 跨 Die 通信开销与 SMT 收益，对 9950X 等多核调优极具价值。 |
| **y-cruncher** | 极限数学计算与超频验稳 | 大规模多线程 FFT / NTT 高精度常数（π）计算，吃满 AVX2/AVX-512 与内存带宽 | 耗时（秒，越低越好）+ **强制数值自校验（Residual Check）** | 区别于传统跑分，每次迭代带**数学确定性校验**，能直接抓出 PBO 负压/EXPO 临界不稳导致的静默算错。 |
| **AIDA64 Cache & Memory** | 缓存层级与内存子系统 | 顺序读/写/拷贝带宽 + 多级工作集（L1/L2/L3/DRAM）随机指针追逐（Pointer Chasing） | 带宽（GB/s）、延迟（ns） | 必须按工作集大小梯度扫描（16 KB → 512 KB → 32 MB → 256 MB）才能绘制完整的缓存-内存延迟阶梯图。 |
| **McCalpin STREAM** | 可持续主存带宽（HPC 黄金标准） | 4 个向量核：`Copy`、`Scale`、`Add`、`Triad`（`a[i] = b[i] + q * c[i]`） | 持续内存带宽（GB/s） | 严格规定数组规模 ≥ **4 × 末级缓存（LLC）** 且多轮取最优/稳态，杜绝“测到 L3 缓存”的虚高带宽。 |
| **CrystalDiskMark / FIO** | 固态/机械硬盘 I/O | 绕过系统缓存（Direct I/O）的 `Seq1M Q8T1/Q1T1`、`Rnd4K Q32T16/Q1T1` 及 70/30 混合读写 | 吞吐（MB/s）、IOPS、平均与尾延迟（P99 / P99.9 μs） | Windows 必须使用 `FILE_FLAG_NO_BUFFERING \| FILE_FLAG_WRITE_THROUGH` + 不可压缩随机数据，防内存页缓存和主控压缩作弊。 |
| **Blender Benchmark** | GPU / CPU 离线路径追踪 | 官方标准场景（monster / junkshop / classroom）固定时间采样 | Samples / min | 固定时长（Fixed-Time）比固定工作量更适配从核显到旗舰独显跨越 50 倍算力差距的设备。 |
| **SPECworkstation 4** | 专业工作站全栈负载 | 23 类行业工作流、80+ 子测试（AI/ML、科研、媒体、产品设计、开发编译） | 参照基准比值（SPEC Ratio）+ 垂直行业分项 | 证明了**“场景化套装（Scenario Profiles）”**是连接底层微基准与真实用户体验的最佳桥梁。 |
| **MLPerf Client & llama-bench** | 本地大模型与端侧 AI | LLM **Prefill（`pp`，算力受限）** 与 **Decode（`tg`，显存/内存带宽受限）**、ONNX/DirectML 推理 | tokens/s、TTFT（首字延迟）、TPOT | 揭示 AI 负载的双面瓶颈：Prefill 看矩阵乘（GEMM/Tensor）算力，Decode 看内存/显存带宽，两者必须拆开测。 |
| **CapFrameX / PresentMon** | 游戏帧时间与瓶颈归因 | 基于 Windows ETW 捕获每帧呈现时间、**GPU Busy**、1% Low / 0.1% Low 帧率与传感器同步 | Avg FPS、1% Low、P99 帧时间、Perf/Watt | **只看平均值会掩盖微卡顿与掉频**；必须同时输出分布分位数（P50/P95/P99）和性能功耗比（Perf/Watt）。 |
| **HWiNFO + BenchMate** | 超频遥测与结果防篡改 | 与基准同步采样的传感器时序、有效频率（Effective Clock）、系统指纹与防时钟漂移 | 时序遥测曲线、能效比、时钟拉伸比 | 调优对比离开硬件上下文（BIOS 版本、内存频率、温度、功耗、有效频率）毫无意义。 |

---

## 2. 硬件调优（超频 / 降压 / 散热对比）场景的特殊挑战

结合实际超频调优工作流（例如在 `BIOS 1022 → 1078 → 1402`、不同风扇曲线、`JEDEC 4800 vs EXPO 6000`、`Stock vs PBO CO -15` 之间反复对比），现有工具存在四大痛点，也是 Caliper 的核心差异化所在：

1. **工具割裂**：用户需要分别打开 Cinebench、AIDA64、CrystalDiskMark、3DMark、CoreCycler、HWiNFO 手动截屏和导出 CSV，再靠 Excel 人工拼图。
2. **缺乏“批次（Batch）”概念**：调优的本质是 **受控变量实验（A/B/C/D 对比）**。每一批次必须自动固化环境标签（BIOS、内存频率/时序、电源计划、用户自定义备注如 `"BIOS 1402 + PTM7950 + CO -15"`），并支持一键叠加图表对比。
3. **有效性能与“虚假高频（Clock Stretching）”分离**：在 AMD PBO 负压调优中，表显频率可能虚高但实际吞吐反而下降。Caliper 通过 **真实算力吞吐 + 有效频率/表显频率比值 + 确定性结果校验**，一眼识别时钟拉伸与静默算错。
4. **能效与热表现缺失**：在同分或微增 3% 性能的前提下，功耗降 20 W、温度降 9 °C 往往比纯跑分更有价值。因此每一项基准都必须产出 **吞吐（Score/Throughput）+ 功耗（Avg/Peak W）+ 温度（Avg/Peak °C）+ 能效比（Perf/Watt）** 四维联动指标。

---

## 3. Caliper 科学测试方法论（六大工程铁律）

为保证多批次对比结果具备统计可信度，Caliper 的测试引擎强制遵循以下规范：

### 3.1 测试生命周期协议
```
[环境指纹采集] → [预热阶段 Warm-up (丢弃)] → [N 次正式迭代 (默认 N=3~5)]
      ↓                                                ↓
[基线空闲检测]                              [同步遥测采样 (250ms~1s)]
      ↓                                                ↓
[结果确定性校验 (Checksum/Residual)] ──→ [统计聚合: Median / TrimmedMean / CV%]
```

### 3.2 统计学质量门禁
- **变异系数（CV = StdDev / Mean）**：
  - `CV < 1.5%`：高可信（绿色，适合精细调优 A/B 对比，如验证 2% 内存时序收益）。
  - `1.5% ≤ CV < 3.5%`：中等波动（黄色，提示可能存在后台进程干扰或轻度降频）。
  - `CV ≥ 3.5%`：不可信警告（红色，建议检查散热撞墙、后台占核或增加冷却间隔）。
- **去极值聚合**：当迭代次数 `N ≥ 5` 时采用去首尾均值（Trimmed Mean）并同步保留中位数（Median）、P5/P95 及原始全部样本点。
- **综合分合成**：跨不同量纲子项（如 GB/s、ns、GFLOP/s、IOPS）一律先相对内置参照基线做比率归一化（越大越好，延迟类取倒数），再使用 **加权几何均值** 合成场景综合分，避免单一指标主导。

### 3.3 防编译器优化与防作弊机制
- **防死代码消除（Anti-DCE）**：所有核心计算输出必须通过 `std::hint::black_box` 消费，并参与最终 CRC64/FNV-1a 或浮点误差校验。
- **内存测试防缓存作弊**：STREAM 数组总容量自动检测系统 L3 总容量并强制设置为 `max(256 MiB, 6 × Total_LLC)`；延迟测试使用预生成随机环链（Sattolo Shuffle，64B Cache-Line 步长对齐）破除硬件预取器（Hardware Prefetcher）。
- **存储测试防系统缓存与压缩作弊**：Windows 下通过 `CreateFileW` 指定 `FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`，扇区对齐缓冲区（4 KiB / 4 MiB），填充不可压缩伪随机熵流（ChaCha/SplitMix64），测试后自动清理临时文件。
- **GPU 测试防驱动裁剪与空转**：使用 `wgpu`（DX12 / Vulkan 后端）提交真实工作组计算（Compute Shader），通过 Staging Buffer 回读校验和验证真实完成，并记录 GPU Timestamp Query 消除 CPU 提交延迟误差。

---

## 4. 五大内置测试场景设计

| 场景 ID | 中文名称 | 覆盖硬件 | 核心子测试组合 | 重点关注指标 |
| :--- | :--- | :--- | :--- | :--- |
| `gaming` | **游戏性能** | CPU + 内存 + GPU + SSD | 1) CPU 单核/4核/8核游戏逻辑与物理模拟<br>2) 缓存与内存延迟阶梯（L1→L3→DRAM ns）<br>3) GPU 着色器吞吐与模拟帧时间分布（1% Low）<br>4) SSD 随机 4K 资产加载（Rnd4K Q1T1 / Q8T4） | 单/少核高频响应、内存延迟（ns）、1% Low、加载延迟 |
| `video_rendering` | **视频渲染与内容创作** | CPU + 内存 + GPU + SSD | 1) CPU 全核持续高吞吐计算（模拟编解码/特效管线，支持长时稳态）<br>2) 多通道内存流带宽（STREAM Triad）<br>3) GPU Compute 滤镜/矩阵处理<br>4) 大文件顺序读写（Seq1M Q8T1，模拟 4K/8K ProRes/RAW 剪辑） | 持续全核吞吐、热稳态衰减率、顺序读写 MB/s、能效比 |
| `scientific_computing` | **科学计算与仿真** | CPU + 内存 | 1) 双精度 FP64 稠密矩阵乘（DGEMM）+ **误差/残差校验**<br>2) 多线程 1D/2D FFT 与蒙特卡洛并行仿真<br>3) **线程扩展性曲线**（1/4/8/16/Max 线程，专查双 CCD 扩展）<br>4) 大内存流带宽（STREAM Copy/Scale/Add/Triad） | FP64 GFLOP/s、多核扩展效率、数值 0 错误率、带宽与温度曲线 |
| `deep_learning` | **深度学习与本地 AI** | CPU + 内存 + GPU + SSD | 1) GPU FP16/FP32 GEMM（模拟 Prefill / 训练算力）<br>2) GPU VRAM 带宽 & PCIe H2D/D2H 拷贝速率<br>3) 内存带宽受限的量化矩阵-向量乘（模拟 LLM Decode `tok/s`）<br>4) 数据集随机小文件多线程读取（模拟 DataLoader） | TFLOP/s、模拟 Prefill/Decode `tok/s`、显存与 PCIe 带宽 |
| `overclock_tuning` | **超频与散热调优对比** | 全硬件 + 深度遥测 | 1) 单核冲频 + 全核重压（短时峰值 vs 持续稳态）<br>2) 内存带宽 + 延迟快测（直击 EXPO/小参收益）<br>3) 确定性数值校验压力段（检出 CO 负压算错与时钟拉伸）<br>4) 自动关联同步功耗/温度/频率曲线 | 批次 Delta%、Perf/Watt、有效频率比、最高温度与降频告警 |

---

## 5. 参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus) 的工程架构经验

调研 `Ray-lea/Argus`（Rust + GPUI Kit 现代 Windows 任务管理器）后，Caliper 吸取并继承以下经实战验证的设计决策：

1. **UI 与领域逻辑彻底解耦**：
   - 借鉴 Argus 的 `argus-core` / `argus-view-logic` / `src-gpui` 分层：所有基准内核、多批次统计对比、图表数据转换与格式化都放在纯 Rust crate 中，**无需编译 GPUI 即可在 2 秒内完成全套单元测试**，极大提升 AI 辅助迭代效率。
2. **原生 GPU 渲染桌面 UI（GPUI Kit）**：
   - 使用 Longbridge `gpui-kit`（封装 `gpui` + `gpui-component` 75+ 组件，原生内建 `BarChart`、`LineChart`、`AreaChart`、`RadarChart` 与高性能数据表格），基于 DirectX 120 FPS 渲染，极低内存占用（相比 Electron/WebView 几乎不抢占测试机 CPU/内存资源，避免“测试工具本身拖慢跑分”）。
3. **分层编译 Profile（`dev` / `quick` / `release`）**：
   - 借鉴 Argus `Cargo.toml`：`dev` 对第三方依赖开 `opt-level = 2`、测试包设 `opt-level = 0`；提供 `quick` profile（无 LTO，接近 release 性能、分钟级增量构建）；正式跑分引擎构建使用 `release`（`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`）。
4. **遥测生态兼容**：
   - 既支持内置 Windows 原生遥测（PCW/PDH、WMI/SMBIOS、DXGI/NVML），又在架构上预留 **Argus `.hist`（ARGH v3 二进制日志）与 HWiNFO `.csv` 一键导入**，无缝衔接用户现有超频日志资产。
