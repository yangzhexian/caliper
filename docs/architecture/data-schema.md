# Caliper 数据模型与持久化格式规范（Schema v1）

本文档定义 `caliper-core` 的版本化数据模型，所有持久化 JSON 必须携带 `schema_version`，确保未来迭代向后兼容。

---

## 1. 目录布局

默认数据根目录：`%LOCALAPPDATA%\dev.caliper.bench\`（可通过 `--data-dir` 或设置项自定义）。

```text
dev.caliper.bench/
├── batches/
│   ├── 20261214-160800-a1b2c3.json       # 单批次完整结果快照（原子写入）
│   └── 20261214-160800-a1b2c3.tel.jsonl  # 可选：高精度遥测时序流（按需加载）
├── presets/
│   └── custom-scenarios.json             # 用户自定义测试套装
└── config.json                           # 应用首选项与主题配置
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
| `composite_score` | `Option<f64>` | 场景加权几何均值综合分（以内置参照基线 = 1000 归一化） |
| `warnings` | `Vec<String>` | 运行期环境警告（如高后台占用、CV 超标、校验失败等） |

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
| `telemetry` | `Option<TelemetrySummary>` | 该单项执行窗口内的 `avg/peak_cpu_temp_c`、`avg/peak_cpu_power_w`、`avg_cpu_clock_mhz`、`avg_effective_clock_mhz`、`avg_gpu_temp_c`、`avg_gpu_power_w` |
| `series_points` | `Vec<SeriesPoint>` | 可选内部曲线点（例如线程扩展曲线 `(threads, gflops)`、缓存延迟阶梯 `(working_set_kb, ns)`、热稳态时间窗吞吐曲线 `(window_end_secs, mb_per_s)`、存储延迟分位数曲线 `P50/P90/P95/P99/P99.9 (percentile, us)`、GPU 帧时间分位数曲线 `P50/P90/P95/P99/P99.9 (percentile, ms)`）；多轮迭代按 `(x_label, x_value)` 保序对齐并以 `SampleStats::primary()` 聚合 |
| `attributes` | `BTreeMap<String, String>` | 可选结构化属性标签（默认空、缺省向后兼容），如 `simd_isa`（`"avx512f"` / `"avx2_fma"` / `"scalar"`）、`model_profile`（如 `"8b_q4_0"`）、存储引擎标签 `io_mode`（`"win32_direct_io"` / `"portable_file_io"`）、`storage_dir`、GPU 运行时标签 `gpu_adapter` / `gpu_backend`（`"dx12"` / `"vulkan"` 等）/ `gpu_device_type`（`"discrete_gpu"` / `"integrated_gpu"` / `"virtual_gpu"` / `"cpu"`）/ `gpu_timing`（`"timestamp_query"` / `"wall_clock"`）/ `gpu_fp16_mode`（`"native_f16"` / `"emulated_f16x2"`）/ `gpu_status`（无硬件 GPU 时为 `"unavailable"`）及可选 `series_unit`（如 `"us"` / `"ms"`） |
| `extra_metrics` | `BTreeMap<String, f64>` | 可选附加数值指标（默认空、缺省向后兼容）：`*_err` 类（如 `residual_rel_err`、`ifft_max_rel_err`、`parseval_rel_err`）跨轮取最坏最大值；其余指标按各轮值经 `SampleStats::primary()` 聚合：<br>• 线程扩展（`cpu.thread_scaling.v1`）：`single_thread_gflops`、`max_thread_gflops`、`mp_ratio`、`linear_scaling_efficiency_pct`、`cross_ccd_8t_to_16t_pct`、`smt_16t_to_max_pct`<br>• 缓存延迟阶梯（`mem.cache_latency_ladder.v1`）：`l1_16kib_ns`、`l2_256kib_ns`、`l3_32mib_ns`、`dram_256mib_ns`、`dram_to_l1_ratio`<br>• 压缩+哈希混合（`cpu.compression_mix.v1`）：`compression_ratio`（原始字节 / 压缩后字节）、`threads`<br>• 固定时长热稳态浸泡（`cpu.thermal_soak.v1`）：`thermal_throttle_index_pct`（首尾窗口衰减率 `((first - last) / first) * 100`，`>= 5.0%` 自动触发 `BenchmarkBatch.warnings` 散热告警）、`first_window_mb_s`、`last_window_mb_s`、`min_window_mb_s`、`soak_duration_secs`、`compression_ratio`、`threads`<br>• 本地大模型 8B Q4_0 Decode GEMV（`llm.decode_q4_cpu.v1` / `llm.decode_q4_gpu.v1`，主指标 `tok/s`，附 `model_profile = "8b_q4_0"` 及 `simd_isa` 或 GPU 运行时属性）：`effective_bandwidth_gb_s`（真实量化权重读取带宽 GB/s）、`tpot_ms`（Time Per Output Token 毫秒，`1000 / tok_s`）、`model_weight_gb`（参照 8B Q4 体量 `4.52` GB）、`residual_rel_err`（相对标量精确参考的最大相对误差，CPU 门限 `< 1e-4`、GPU 门限 `< 1e-3`）<br>• GPU FP32 着色算力（`gpu.fp32_compute.v1`，主指标 `GFLOP/s`）：`tflops`、`residual_rel_err`<br>• GPU FP16 分块矩阵乘（`gpu.fp16_gemm.v1`，主指标 `GFLOP/s`）：`tflops`、`residual_rel_err`（附 `gpu_fp16_mode` 属性）<br>• GPU 显存带宽（`gpu.vram_bandwidth.v1`，主指标 Triad `GB/s`）：`copy_gb_s`、`triad_gb_s`、`buffer_mib`<br>• GPU PCIe 双向传输（`gpu.pcie_transfer.v1`，主指标双向平均 `GB/s`）：`h2d_gb_s`、`d2h_gb_s`、`transfer_mib`<br>• GPU 多帧渲染节奏（`gpu.frame_pacing_sim.v1`，主指标 `Avg FPS`）：`avg_fps`、`one_percent_low_fps`、`point_one_percent_low_fps`、`avg_frame_ms`、`p95_frame_ms`、`p99_frame_ms`（`series_points` 含 `P50/P90/P95/P99/P99.9` 帧时间 ms，`series_unit = "ms"`）<br>• 存储顺序 1 MiB（`storage.seq1m_q8t1.v1` / `storage.seq1m_q1t1.v1`，主指标 `read_mb_s`）：`read_mb_s`、`write_mb_s`、`read_iops`、`write_iops`、`p99_read_lat_us`、`p99_write_lat_us`<br>• 存储随机 4 KiB 高并发（`storage.rnd4k_q32t16.v1`，主指标 `read_iops`）：`read_iops`、`write_iops`、`read_mb_s`、`write_mb_s`、`p50_lat_us`、`p95_lat_us`、`p99_lat_us`<br>• 存储随机 4 KiB 低延迟（`storage.rnd4k_q1t1.v1`，主指标 `read_iops`）：`read_iops`、`write_iops`、`read_mb_s`、`write_mb_s`、`avg_lat_us`、`p50_lat_us`、`p95_lat_us`、`p99_lat_us`（`series_points` 含 `P50/P90/P95/P99/P99.9` 延迟 μs）<br>• 存储 70R/30W 混合 4 KiB（`storage.mixed_70r30w_4k.v1`，主指标 `total_iops`）：`total_iops`、`read_iops`、`write_iops`、`total_mb_s`、`p99_read_lat_us`、`p99_write_lat_us` |

---

## 3. 版本演进与兼容性约束

1. **只增不删（Additive-only）**：v1 内新增字段必须标记 `#[serde(default)]`，保证旧批次 JSON 永远可被新版 Caliper 无损打开。
2. **基准算法变更必须升 workload 版本号**：如果修改了某个测试内核的算法导致同硬件得分变化，必须将 `workload_id` 升级（如 `cpu.fp64_gemm_mt.v2`），绝不允许用新算法得分直接和旧算法批次画在同一条柱状图上产生虚假增幅。
