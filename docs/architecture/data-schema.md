# Caliper 数据模型与持久化格式规范（Schema v1）

本文档定义 `caliper-core` 的版本化数据模型，所有持久化 JSON 必须携带 `schema_version`，确保未来迭代向后兼容。

---

## 1. 目录布局

默认数据根目录按以下优先级解析（便携目录优先，不默认写入 C 盘用户目录）：

1. 启动参数 `--data-dir <path>`（CLI 与桌面端均支持，优先级最高）
2. 环境变量 `CALIPER_DATA_DIR`
3. 开发环境构建（可执行文件位于 `<workspace>/target/**`）：`<workspace>/data/`（已加入 `.gitignore`，供 debug / quick / release 及 CLI / 桌面端共享）
4. 安装/便携目录：`<exe_dir>/data/`（先探测目录可写性）
5. 只读安装目录兜底（如 `C:\Program Files`）：`%LOCALAPPDATA%\dev.caliper.bench\`，仍不可写时兜底至系统临时目录

```text
<data_dir>/
├── batches/
│   ├── 20261214-160800-a1b2c3.json       # 单批次完整结果快照（原子写入）
│   └── 20261214-160800-a1b2c3.tel.jsonl  # 可选：高精度遥测时序流（按需加载）
├── presets/
│   └── custom-scenarios.json             # 用户自定义测试套装
└── config.json                           # 应用首选项（主题、语言、测试策略与数据源）
```

---

## 2. 核心实体定义

### 2.1 `BenchmarkBatch`（批次根对象）

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `schema_version` | `u32` | 固定为 `1`（破坏性变更须递增并提供迁移函数） |
| `id` | `String` | 全局唯一批次 ID（时间前缀 + 短随机后缀，按字典序即时间序） |
| `label` | `String` | 人类可读批次名称（如 `"BIOS 1402 / Stock 4800"`） |
| `tags` | `Vec<String>` | 结构化标签（如 `["bios:1402", "ram:expo6000", "pbo:co-15"]`） |
| `notes` | `String` | 自由备注（如更换硅脂、风扇曲线改动等） |
| `scenario_id` | `String` | 所属场景 ID（`gaming` / `video_rendering` / `scientific_computing` / `deep_learning` / `overclock_tuning` / `custom`） |
| `created_at_utc` | `String` | RFC 3339 时间戳 |
| `app_version` | `String` | 运行该批次的 Caliper 版本号 |
| `hardware` | `HardwareFingerprint` | 运行时刻固化的整机硬件与系统配置快照 |
| `results` | `Vec<WorkloadResult>` | 本批次执行的全部子测试结果 |
| `composite_score` | `Option<f64>` | 场景或自定义预设的加权几何均值综合分（以当前 `BASELINE_VERSION` 参照基线 = 1000 归一化） |
| `warnings` | `Vec<String>` | 运行期环境警告（如高后台占用、CV 超标、校验失败等） |
| `baseline_version` | `Option<String>` | 计算本批次持久化归一化分所用的参照基线注册表版本（当前为 `"caliper-ref-2026-v1"`）；`#[serde(default, skip_serializing_if = "Option::is_none")]`，M0–M4 旧批次为 `None` |
| `preset_id` | `Option<String>` | 若通过自定义场景预设执行，记录对应 `CustomPreset.id`；`#[serde(default, skip_serializing_if = "Option::is_none")]` |
| `preset_name` | `Option<String>` | 若通过自定义场景预设执行，固化运行时刻的预设显示名称 `CustomPreset.name`（即使后续预设被删除/改名仍可追溯）；`#[serde(default, skip_serializing_if = "Option::is_none")]` |
| `run_profile` | `Option<RunProfile>` | 可选执行策略元数据（WP-504/506/507/508 新增，`#[serde(default, skip_serializing_if = "Option::is_none")]`）：`mode`（`quick` / `standard` / `rounds` / `stress`）、`iterations`、`passes`、`target_duration_secs`、`elapsed_secs`、`stopped_early`、`stress_target`（`cpu` / `gpu` / `cpu_gpu`）、`stress_intensity`（`standard` / `maximum` / `thermal` / `hotspot`） |

### 2.2 `HardwareFingerprint`（硬件指纹快照）

用于多批次对比时自动生成 **Environment Diff**，防止把“其实改了内存频率或电源计划”的测试误判为散热收益：

- `cpu_model`, `physical_cores`, `logical_processors`, `ccd_count_estimate`
- `motherboard_vendor`, `motherboard_product`, `bios_version`
- `memory_total_gib`, `memory_configured_mt_s`, `memory_dimm_count`
- `gpu_adapters`: `Vec<String>`
- `storage_devices`: `Vec<String>`
- `os_version`, `power_plan`

### 2.3 `WorkloadResult`（单项基准结果）

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `workload_id` | `String` | 唯一工作负载标识（如 `cpu.fp64_gemm_mt`、`mem.stream_triad`） |
| `display_name` | `String` | 展示名称 |
| `subsystem` | `Subsystem` | `Cpu \| Memory \| Gpu \| Storage \| System` |
| `unit` | `MetricUnit` | `Gflops \| GbPerSec \| MbPerSec \| Nanoseconds \| Iops \| TokensPerSec \| Fps \| Points \| Seconds` |
| `direction` | `ScoreDirection` | `HigherIsBetter \| LowerIsBetter` |
| `samples` | `Vec<f64>` | 全部正式迭代的原始测量值（已剔除 Warm-up）；对于持续热稳态类负载（`is_sustained() == true`，如 `cpu.thermal_soak.v1`），直接记录该次固定时长运行产出的各时间窗口 `series_points` 吞吐值，使 `summary` 与 `cv_percent` 真实反映长时热稳态波动 |
| `summary` | `SampleStats` | `mean`、`median`、`trimmed_mean`、`min`、`max`、`std_dev`、`cv_percent`、`p95` |
| `normalized_score` | `f64` | 相对参照基线（`reference_value`）换算出的无量纲分值（基线 = 1000.0） |
| `duration_ms` | `u64` | 该单项总耗时（毫秒） |
| `verification` | `VerificationStatus` | `Passed { checksum }` / `Failed { expected, actual }` / `NotApplicable` |
| `started_at_utc` | `Option<String>` | 正式迭代窗口开始时的 RFC 3339 UTC 时间戳（位于 `run_warmup` 之后，供实时采样与 WP-303 外部日志时间窗对齐；缺省向后兼容） |
| `ended_at_utc` | `Option<String>` | 正式迭代窗口结束时的 RFC 3339 UTC 时间戳（缺省向后兼容） |
| `telemetry` | `Option<TelemetrySummary>` | 该单项执行窗口内的遥测聚合摘要（详见 2.4） |
| `series_points` | `Vec<SeriesPoint>` | 可选内部曲线点（例如线程扩展曲线 `(threads, gflops)`、缓存延迟阶梯 `(working_set_kb, ns)`、热稳态时间窗吞吐曲线 `(window_end_secs, mb_per_s)`、存储延迟分位数曲线 `P50/P90/P95/P99/P99.9 (percentile, us)`、GPU 帧时间分位数曲线 `P50/P90/P95/P99/P99.9 (percentile, ms)`）；多轮迭代按 `(x_label, x_value)` 保序对齐并以 `SampleStats::primary()` 聚合 |
| `attributes` | `BTreeMap<String, String>` | 可选结构化属性标签（默认空、缺省向后兼容），如 `simd_isa`（`"avx512f"` / `"avx2_fma"` / `"scalar"`）、`stress_target`（`"cpu"` / `"gpu"` / `"cpu_gpu"`）、`stress_intensity`（`"standard"` / `"maximum"` / `"thermal"` / `"hotspot"`）、`gemm_batch_reps`、`rotation_pairs` / `rotation_rounds` / `rotation_batch_reps`、`core_group`（`Hotspot` 单 CCD 亲和性核组如 `"8C/16T"`）、`model_profile`（如 `"8b_q4_0"`）、存储引擎标签 `io_mode`（`"win32_direct_io"` / `"portable_file_io"`）、`storage_dir`、GPU 运行时标签 `gpu_adapter` / `gpu_backend`（`"dx12"` / `"vulkan"` 等）/ `gpu_device_type`（`"discrete_gpu"` / `"integrated_gpu"` / `"virtual_gpu"` / `"cpu"`）/ `gpu_timing`（`"timestamp_query"` / `"wall_clock"`）/ `gpu_fp16_mode`（`"native_f16"` / `"emulated_f16x2"`）/ `gpu_status`（无硬件 GPU 时为 `"unavailable"`）及可选 `series_unit`（如 `"us"` / `"ms"`） |
| `extra_metrics` | `BTreeMap<String, f64>` | 可选附加数值指标（默认空、缺省向后兼容）：`*_err` 类（如 `residual_rel_err`、`ifft_max_rel_err`、`parseval_rel_err`）跨轮取最坏最大值；其余指标按各轮值经 `SampleStats::primary()` 聚合：<br>• 线程扩展（`cpu.thread_scaling.v1`）：`single_thread_gflops`、`max_thread_gflops`、`mp_ratio`、`linear_scaling_efficiency_pct`、`cross_ccd_8t_to_16t_pct`、`smt_16t_to_max_pct`<br>• 缓存延迟阶梯（`mem.cache_latency_ladder.v1`）：`l1_16kib_ns`、`l2_256kib_ns`、`l3_32mib_ns`、`dram_256mib_ns`、`dram_to_l1_ratio`<br>• 压缩+哈希混合（`cpu.compression_mix.v1`）：`compression_ratio`（原始字节 / 压缩后字节）、`threads`<br>• 固定时长热稳态浸泡（`cpu.thermal_soak.v1`）：`thermal_throttle_index_pct`（首尾窗口衰减率 `((first - last) / first) * 100`，`>= 5.0%` 自动触发 `BenchmarkBatch.warnings` 散热告警）、`first_window_mb_s`、`last_window_mb_s`、`min_window_mb_s`、`soak_duration_secs`、`compression_ratio`、`threads`<br>• 本地大模型 8B Q4_0 Decode GEMV（`llm.decode_q4_cpu.v1` / `llm.decode_q4_gpu.v1`，主指标 `tok/s`，附 `model_profile = "8b_q4_0"` 及 `simd_isa` 或 GPU 运行时属性）：`effective_bandwidth_gb_s`（真实量化权重读取带宽 GB/s）、`tpot_ms`（Time Per Output Token 毫秒，`1000 / tok_s`）、`model_weight_gb`（参照 8B Q4 体量 `4.52` GB）、`residual_rel_err`（相对标量精确参考的最大相对误差，CPU 门限 `< 1e-4`、GPU 门限 `< 1e-3`）<br>• GPU FP32 着色算力（`gpu.fp32_compute.v1`，主指标 `GFLOP/s`）：`tflops`、`residual_rel_err`<br>• GPU FP16 分块矩阵乘（`gpu.fp16_gemm.v1`，主指标 `GFLOP/s`）：`tflops`、`residual_rel_err`（附 `gpu_fp16_mode` 属性）<br>• GPU 显存带宽（`gpu.vram_bandwidth.v1`，主指标 Triad `GB/s`）：`copy_gb_s`、`triad_gb_s`、`buffer_mib`<br>• GPU PCIe 双向传输（`gpu.pcie_transfer.v1`，主指标双向平均 `GB/s`）：`h2d_gb_s`、`d2h_gb_s`、`transfer_mib`<br>• GPU 多帧渲染节奏（`gpu.frame_pacing_sim.v1`，主指标 `Avg FPS`）：`avg_fps`、`one_percent_low_fps`、`point_one_percent_low_fps`、`avg_frame_ms`、`p95_frame_ms`、`p99_frame_ms`（`series_points` 含 `P50/P90/P95/P99/P99.9` 帧时间 ms，`series_unit = "ms"`）<br>• 存储顺序 1 MiB（`storage.seq1m_q8t1.v1` / `storage.seq1m_q1t1.v1`，主指标 `read_mb_s`）：`read_mb_s`、`write_mb_s`、`read_iops`、`write_iops`、`p99_read_lat_us`、`p99_write_lat_us`<br>• 存储随机 4 KiB 高并发（`storage.rnd4k_q32t16.v1`，主指标 `read_iops`）：`read_iops`、`write_iops`、`read_mb_s`、`write_mb_s`、`p50_lat_us`、`p95_lat_us`、`p99_lat_us`<br>• 存储随机 4 KiB 低延迟（`storage.rnd4k_q1t1.v1`，主指标 `read_iops`）：`read_iops`、`write_iops`、`read_mb_s`、`write_mb_s`、`avg_lat_us`、`p50_lat_us`、`p95_lat_us`、`p99_lat_us`（`series_points` 含 `P50/P90/P95/P99/P99.9` 延迟 μs）<br>• 存储 70R/30W 混合 4 KiB（`storage.mixed_70r30w_4k.v1`，主指标 `total_iops`）：`total_iops`、`read_iops`、`write_iops`、`total_mb_s`、`p99_read_lat_us`、`p99_write_lat_us` |

### 2.4 `TelemetrySummary`（单项遥测聚合摘要）

所有新增字段均标记 `#[serde(default, skip_serializing_if = "Option::is_none")]`，确保 v1 历史 JSON 无损反序列化：

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `avg_cpu_temp_c` / `peak_cpu_temp_c` | `Option<f64>` | CPU 窗口平均 / 峰值温度（°C） |
| `avg_cpu_power_w` / `peak_cpu_power_w` | `Option<f64>` | CPU 窗口平均 / 峰值功耗（W） |
| `avg_cpu_clock_mhz` | `Option<f64>` | CPU 表显平均频率（MHz，Windows PDH `Processor Frequency × % Processor Performance / 100`） |
| `avg_effective_clock_mhz` | `Option<f64>` | CPU 活跃核心有效平均频率（MHz，PawnIO 多核 `APERF` 负载期过滤休眠 C-state 核心后聚合，避免部分核心负载下误报时钟拉伸） |
| `avg_cpu_util_pct` | `Option<f64>` | CPU 窗口真实忙碌时间占比（0–100%，优先由 Windows `GetSystemTimes` 内核忙碌时间差计算，回退 PDH `% Processor Time`，不受降频折算影响） |
| `avg_mem_used_gib` | `Option<f64>` | 窗口平均物理内存已用量（GiB） |
| `clock_stretch_ratio` | `Option<f64>` | 有效频率 / 表显频率比值（`avg_effective_clock_mhz / avg_cpu_clock_mhz`） |
| `clock_stretching_detected` | `Option<bool>` | 高负载（利用率 ≥ 50% 或未知）下 `clock_stretch_ratio < 0.94` 时为 `true` 并自动追加批次警告 |
| `avg_gpu_temp_c` / `peak_gpu_temp_c` | `Option<f64>` | GPU 窗口平均 / 峰值温度（°C，M3 WP-302/303 填充） |
| `avg_gpu_power_w` / `peak_gpu_power_w` | `Option<f64>` | GPU 窗口平均 / 峰值功耗（W） |
| `avg_gpu_clock_mhz` | `Option<f64>` | GPU 平均核心频率（MHz） |
| `peak_gpu_mem_used_mib` | `Option<f64>` | GPU 峰值显存占用（MiB） |
| `avg_gpu_fan_pct` | `Option<f64>` | GPU 平均风扇转速占比（%） |
| `avg_gpu_util_pct` | `Option<f64>` | GPU 平均引擎占用率（%，WP-504 新增，由原生 NVML/ADL/DXGI 或 Argus/HWiNFO 填充） |
| `steady_cpu_temp_c` / `steady_cpu_power_w` / `steady_effective_clock_mhz` | `Option<f64>` | 后 1/3 热稳态时间窗内的 CPU 稳态均温（°C）、稳态功耗（W）与稳态有效频率（MHz）（WP-507 新增，`sample_count >= 3` 时聚合填充，缺省向后兼容） |
| `steady_gpu_temp_c` / `steady_gpu_power_w` / `steady_gpu_clock_mhz` | `Option<f64>` | 后 1/3 热稳态时间窗内的 GPU 稳态均温（°C）、稳态功耗（W）与稳态核心频率（MHz）（WP-507 新增） |
| `avg_board_temp_c` / `peak_board_temp_c` | `Option<f64>` | **已弃用（WP-505）**：仅保留 Schema v1 历史批次 JSON 反序列化兼容；新批次不再采集、聚合或序列化主板温度（恒为 `None` 且省略输出） |
| `ccd_temp_delta_c` | `Option<f64>` | 双 CCD 温差均值（`\|CCD1 - CCD2\|`，°C，由 PawnIO AMD SMU、HWiNFO 共享内存、LibreHardwareMonitor 或 WP-303 外部传感器日志聚合填充） |
| `sample_count` | `Option<u32>` | 参与聚合的遥测采样点数量 |
| `source` | `Option<String>` | 遥测数据源标识：原生实时组合值包括 `"windows_pdh_nvml"`、`"windows_pdh_adl"`、`"windows_pdh_gpu"`、`"windows_pdh_cpu"`、`"nvml"` / `"adl"` / `"windows_gpu"`；进程内提权/内核驱动与共享内存采集后缀包括 `"+pawnio"`（官方签名 PawnIO 驱动直采 AMD SMU / Intel MSR CPU 温度、封装功耗与有效频率）、`"+hwinfo_shm"`（HWiNFO64 Shared Memory v2）、`"+lhm_wmi"`（LibreHardwareMonitor / OpenHardwareMonitor COM WMI）、`"+acpi_wmi"`（Windows ACPI 热区 COM WMI）；外部日志导入值包括 `"argus_hist"`、`"hwinfo_csv"`；按时间窗合并后以 `+` 拼接去重（如 `"windows_pdh_nvml+pawnio"`、`"windows_pdh_nvml+hwinfo_shm"`、`"windows_pdh_nvml+argus_hist"`） |

### 2.5 `TelemetrySample`（`<batch_id>.tel.jsonl` 时序流单行格式）

以 JSON Lines 原子落盘（先写 `.tel.jsonl.tmp` 再 rename），每行对应一个 500 ms 步长采样点：

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `timestamp_utc` | `String` | 采样时刻 RFC 3339 UTC 时间戳 |
| `elapsed_ms` | `u64` | 距当前工作负载采样窗口启动的毫秒数 |
| `workload_id` | `Option<String>` | 所属工作负载 ID（探针模式可为空） |
| `cpu_util_pct` | `Option<f64>` | 系统总 CPU 利用率（0–100%） |
| `cpu_clock_mhz` | `Option<f64>` | 系统平均 CPU 表显频率（MHz） |
| `cpu_effective_clock_mhz` | `Option<f64>` | CPU 有效频率（MHz，若传感器支持） |
| `cpu_temp_c` | `Option<f64>` | CPU 温度（°C，缺失时省略） |
| `ccd_temp_delta_c` | `Option<f64>` | 双 CCD 瞬时温差 `\|CCD1 - CCD2\|`（°C，缺失时省略；旧 `.tel.jsonl` 缺省向后兼容） |
| `cpu_power_w` | `Option<f64>` | CPU 功耗（W，缺失时省略） |
| `mem_used_gib` | `Option<f64>` | 实时已用物理内存（GiB） |
| `gpu_temp_c` / `gpu_power_w` / `gpu_clock_mhz` / `gpu_mem_used_mib` / `gpu_fan_pct` / `gpu_util_pct` | `Option<f64>` | GPU 实时传感字段（缺失时省略；`gpu_util_pct` 为 WP-504 新增） |
| `board_temp_c` | `Option<f64>` | **已弃用（WP-505）**：仅保留 Schema v1 历史 `.tel.jsonl` 反序列化兼容；新采集与导入流不再填充或输出该字段 |
| `per_core_util_pct` | `Vec<f64>` | 按 `(processor_group, logical_index)` 排序的逐逻辑核利用率（空时省略） |
| `per_core_clock_mhz` | `Vec<f64>` | 按 `(processor_group, logical_index)` 排序的逐逻辑核频率 MHz（空时省略） |

### 2.6 `BatchDelta`（多批次对比行遥测与能效增量字段）

`compare_batches` 生成的 `ComparisonReport` 对比行条目（所有新增字段均标记 `#[serde(default)]`）：

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `perf_per_watt` | `Option<f64>` | 该项归一化能效比（`normalized_score / avg_power_w`，pts/W） |
| `perf_per_watt_delta_percent` | `Option<f64>` | 相对基线批次的 Perf/Watt 变化率（%，正值表示能效提升；基线为 `0.0`） |
| `avg_power_w` | `Option<f64>` | 按子系统优先选取的平均功耗（GPU 项优先 `avg_gpu_power_w`，其余取 `avg_cpu_power_w`，W） |
| `peak_temp_c` | `Option<f64>` | 按子系统优先选取的峰值温度（GPU 项优先 `peak_gpu_temp_c`，其余取 `peak_cpu_temp_c`，°C） |
| `peak_temp_delta_c` | `Option<f64>` | 相对基线批次的峰值温差（`target_peak_temp_c - baseline_peak_temp_c`，°C，负值表示降温） |
| `ccd_temp_delta_c` | `Option<f64>` | 来自 `TelemetrySummary.ccd_temp_delta_c` 的双 CCD 温差（°C） |
| `steady_temp_c` / `steady_temp_delta_c` | `Option<f64>` | 后 1/3 稳态均温及相对基线温差（°C，负值表示降温，WP-507 新增） |
| `steady_power_w` / `steady_power_delta_w` | `Option<f64>` | 后 1/3 稳态功耗及相对基线功耗差（W，WP-507 新增） |
| `steady_effective_clock_mhz` / `steady_effective_clock_delta_mhz` | `Option<f64>` | 后 1/3 稳态有效频率（GPU 为核心频率）及相对基线频率差（MHz，正值表示更高稳态频率，WP-507 新增） |
| `thermal_throttle_index_pct` / `thermal_throttle_index_delta_pct` | `Option<f64>` | 持续负载首尾吞吐衰减率（TTI %）及相对基线差值（百分点，负值表示衰减更低，WP-507 新增） |
| `clock_stretching_suspect` | `bool` | 本批次内有效/表显频率比异常或跨批次同频掉分触发的时钟拉伸标记 |

### 2.7 `AppConfig`（`<data_dir>/config.json` 应用首选项）

采用 `#[serde(default)]` 与宽松反序列化，确保旧版本配置文件升级无损：

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `schema_version` | `u32` | `1` | Schema 版本号 |
| `theme` | `ThemePreference` | `"system"` | 主题模式：`system` / `dark` / `light` |
| `language` | `LanguagePreference` | `"system"` | 界面语言：`system`（跟随系统） / `zh_cn`（简体中文） / `en`（English），非法值自动回退至 `system` |
| `default_iterations` | `usize` | `3` | 默认每项测试迭代次数（`1..=20`） |
| `cooldown_ms` | `u64` | `500` | 测试项间冷却间隔毫秒（`0..=60000`） |
| `quick_mode` | `bool` | `false` | 默认是否启用快速模式 |
| `enable_telemetry` | `bool` | `true` | 默认是否启用实时遥测 |
| `run_as_admin` | `bool` | `false` | 可选启动时主动请求 Windows UAC 管理员权限（`#[serde(default)]`，默认关闭，标准用户启动） |
| `storage_dir` | `Option<String>` | `None` | 存储测试暂存目录覆盖 |
| `gpu_adapter_filter` | `Option<String>` | `None` | GPU 适配器名称筛选关键词 |
| `argus_history_dir` | `Option<String>` | `None` | Argus `.hist` 历史目录覆盖 |

### 2.8 `PresetCatalog` 与 `CustomPreset`（`<data_dir>/presets/custom-scenarios.json`）

以原子写入（先写 `custom-scenarios.json.tmp` 再 `rename`）持久化用户自定义测试套装，缺文件时返回空目录；采用 Schema v1 兼容结构：

**`PresetCatalog`（根对象）**：

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `schema_version` | `u32` | `1` | 固定为 `1`（高于当前支持版本时拒绝读取并返回 `UnsupportedSchema`） |
| `presets` | `Vec<CustomPreset>` | `[]` | 已保存的自定义场景预设列表 |

**`CustomPreset`（单条自定义预设）**：

| 字段 | 类型 | 默认值 / 约束 | 说明 |
| :--- | :--- | :--- | :--- |
| `id` | `String` | 自动生成唯一 slug | URL 安全的唯一预设标识（留空写入时由 `name` 生成，纯非 ASCII 名称生成 `preset-<8hex>`） |
| `name` | `String` | 必填、非空、库内不区分大小写唯一 | 预设展示名称（如 `"CPU + Memory Tuning"`） |
| `description` | `String` | `""` | 预设用途说明 |
| `workloads` | `Vec<ScenarioWorkloadWeight>` | 至少 1 项，去重且正权重自动归一化总和为 `1.0` | 包含 `{ workload_id, weight }` 列表，按首次出现保序去重 |
| `default_iterations` | `usize` | `3`（范围 `1..=20`） | 未在运行期显式覆盖时的默认迭代次数 |
| `cooldown_ms` | `u64` | `500`（范围 `0..=60000`） | 正式模式下负载间冷却间隔（毫秒） |
| `soak_duration_secs` | `Option<u64>` | `None`（若指定须 `>= 1`） | 包含持续浸泡类负载时的默认时长覆盖（秒）；`skip_serializing_if = "Option::is_none"` |
| `created_at_utc` | `String` | RFC 3339 UTC | 创建时间戳（更新已有 `id` 时保持不变） |
| `updated_at_utc` | `String` | RFC 3339 UTC | 最近更新时间戳 |

---

## 3. 版本演进与兼容性约束

1. **只增不删（Additive-only）**：v1 内新增字段必须标记 `#[serde(default)]`，保证旧批次 JSON 永远可被新版 Caliper 无损打开。
2. **基准算法变更必须升 workload 版本号**：如果修改了某个测试内核的算法导致同硬件得分变化，必须将 `workload_id` 升级（如 `cpu.fp64_gemm_mt.v2`），绝不允许用新算法得分直接和旧算法批次画在同一条柱状图上产生虚假增幅。
3. **参照基线变更必须升 `BASELINE_VERSION` 且对比期统一重算**：参照基线集中定义于 `caliper-core::baselines`（详见 [scoring-baselines.md](./scoring-baselines.md)）；`compare_batches` 检测到参与对比的批次 `baseline_version` 不一致（含旧批次 `None`）时，自动追加告警并基于原始 `summary.primary()` 统一按当前基线重算对比分与 `Perf/Watt`。
