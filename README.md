# Caliper

**简约、现代、高性能的 Windows 全硬件基准测试、持续拷机与多批次调优对比工具**（基于 **Rust + GPUI Kit** 构建，架构与交互参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)）。

Caliper 专为 CPU 超频 / PBO 负压、内存 EXPO 与小参优化、显卡调压超频、散热改造（硅脂 / PTM7950 相变片 / 水冷调校）及整机升级前后 A/B/C 对比而打造，将 **CPU、内存/缓存、GPU、存储** 20 项原生基准测试、4 档持续烤机、500 ms 原生遥测与多批次可视化对比融为一体。

---

## 核心功能

### 1. 20 项原生全硬件基准测试（4 大子系统 + 结果防静默算错校验）
所有算力内核均使用 `std::hint::black_box` 防止编译器死代码消除，关键计算核附带确定性校验和/解析残差检查（直接暴露 PBO CO 负压不稳定导致的静默算错），统一锚定公开透明的版本化参照基线 **`caliper-ref-2026-v1`（`1000 pts`）**：

- **CPU（6 项）**：单核标量加速（`cpu.scalar_boost.v1`）、AVX2/AVX-512 运行时分发 FP64 分块 DGEMM（`cpu.fp64_gemm_mt.v2`）、64K 点复数 FP64 FFT/IFFT（`cpu.fft_fp64_mt.v1`）、`1 → LogicalMax` 线程扩展扫描（`cpu.thread_scaling.v1`）、多线程 LZ4 压缩 + 整数哈希混合（`cpu.compression_mix.v1`）、热稳态持续吞吐（`cpu.thermal_soak.v1`）。
- **内存与缓存（3 项）**：超越 LLC 规模的持续 STREAM Triad 带宽（`mem.stream_triad.v1`）、`16 KiB → 256 MiB` Sattolo 随机环链 L1/L2/L3/DRAM 指针追逐延迟阶梯（`mem.cache_latency_ladder.v1`）、CPU 主存 8B Q4_0 LLM Decode 等效 `tok/s`（`llm.decode_q4_cpu.v1`）。
- **GPU（6 项，`wgpu` DX12/Vulkan 跨厂商计算）**：FP32 着色算力（`gpu.fp32_compute.v1`）、共享内存分块 FP16 GEMM（`gpu.fp16_gemm.v1`）、大缓冲显存 STREAM Triad 带宽（`gpu.vram_bandwidth.v1`）、PCIe Host ↔ Device 双向传输带宽（`gpu.pcie_transfer.v1`）、1080p 多帧渲染节奏 Avg FPS / 1% Low / P99（`gpu.frame_pacing_sim.v1`）、GPU 显存 8B Q4_0 LLM Decode `tok/s`（`llm.decode_q4_gpu.v1`）。
- **存储（5 项，Windows Direct I/O 无缓存直通）**：绕过系统页缓存（`FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`）测试 `Seq1M Q8T1`、`Seq1M Q1T1`、`Rnd4K Q32T16`、`Rnd4K Q1T1`、`70R/30W Mixed 4K`，输出 MB/s、IOPS 与 P99 延迟（μs）并自动清理临时测试文件。

### 2. 五大场景化套装与自定义测试编排
- 内置 5 套加权几何均值场景：`gaming`（游戏性能）、`video_rendering`（视频渲染与内容创作）、`scientific_computing`（科学计算与并行仿真）、`deep_learning`（深度学习与本地 AI）、`overclock_tuning`（超频与散热调优对比）。
- 支持桌面端与 CLI 创建、克隆、编辑、删除自定义测试套装（持久化于 `<data_dir>/presets/custom-scenarios.json`），自由配置测试项、权重、轮次与冷却间隔。

### 3. 专用 CPU / GPU / 双烤持续压力测试
- **4 档 CPU 持续压测强度**：
  - `standard`（标准稳态）：均衡多线程浮点与内存压力；
  - `max`（极限算力）：高密度 AVX2/AVX-512 矩阵满载；
  - `thermal`（全核极限温升）：High-PPT L1 旋转核，复现 ~200 W / 95 °C 全核散热上限；
  - `hotspot`（单 CCD 高热流热点）：复现单 CCD 局部热密度与硅脂/相变片接触热阻极限。
- 支持 **CPU 单烤 / GPU 单烤 / CPU+GPU 双烤**，默认 10 分钟（可选 5 / 20 分钟或自定义时长），烤机线程运行于 `THREAD_PRIORITY_IDLE` 保证满载时 UI 丝滑无卡顿，全程逐位自校验并自动统计**后 1/3 热稳态均温、稳态功耗与稳态有效频率**。

### 4. 零子进程原生硬件指纹、500 ms 实时遥测与生态导入
- **零弹窗、零杀软误报**：全程采用进程内原生 Win32 API（SMBIOS、注册表、DXGI、SetupAPI、`powrprof`）毫秒级采集 13 项硬件环境指纹，杜绝任何隐藏 `powershell` / `cmd.exe` 子进程；默认以 `asInvoker` 零 UAC 弹窗启动，可在设置页按需启用管理员提权。
- **实时多源遥测（500 ms 采样）**：Windows PDH/PCW 真实忙碌占比与有效频率（含时钟拉伸检测）、NVIDIA **NVML**、AMD **ADL** / DXGI；配合用户按需安装的官方微软签名 [PawnIO](https://pawnio.eu/) 驱动与内嵌签名模块，可直读 AMD Zen 1–5 SMN / Intel MSR 封装温度与功耗。
- **日志生态打通**：支持一键导入并按时间窗口自动关联 **Argus `.hist`**（ARGH v3）与 **HWiNFO `.csv`** 传感器日志。

### 5. 原生桌面 UI 与多格式对比报告中心
- **现代 GPUI Kit 原生桌面壳**：中/英双语即时切换、深色/浅色/跟随系统主题；内置 Argus 风格 500 ms 平滑实时监控看板、多批次紧凑数值矩阵与趋势折线/温频时序/线程与缓存曲线/六维能力雷达/Perf-per-Watt 散点图对比，以及批次库与硬件变量差异高亮（Hardware Diff）抽屉。
- **多格式对比报告导出**：支持一键导出 **Markdown**（适配 Obsidian / GitHub / 论坛）、**UTF-8 BOM CSV**（Windows Excel 无乱码）、**离线单文件 HTML**、**4 类纯矢量 SVG**、**中英双语 2× PNG** 及完整 **Bundle 报告包**。

---

## 获取与安装

前往 [GitHub Releases](../../releases) 下载最新 Windows (x86_64) 发行包：

| 发行形式 | 文件名 | 适用场景 | 默认数据目录 |
| :--- | :--- | :--- | :--- |
| **便携版 ZIP** | `Caliper-<version>-windows-x86_64-portable.zip` | 免安装、解压即用、U 盘随身携带测机 | `<解压目录>\data` |
| **标准安装版** | `Caliper-<version>-windows-x86_64-setup.exe` | 中英双语向导、每用户免提权安装（默认 `%LOCALAPPDATA%\Programs\Caliper`）、开始菜单/桌面快捷方式、可选加入用户 `PATH` | `<安装目录>\data`（若安装于只读目录则自动回落 `%LOCALAPPDATA%\dev.caliper.bench`） |
| **校验清单** | `SHA256SUMS.txt` | 核验下载产物完整性 | — |

### 关键特性说明
- **零强制提权**：安装程序与主程序清单均为每用户 / `asInvoker` 权限，双击即可运行；仅在需要读取底层 MSR 硬件传感器时可在「设置」页按需提权。
- **卸载默认保留数据**：NSIS 卸载向导默认保留历史批次、自定义套装与配置，仅在主动勾选清除选项时移除。
- **数据目录优先级**：`--data-dir` 参数 > `CALIPER_DATA_DIR` 环境变量 > 便携 `<exe_dir>\data`（可写时） > `%LOCALAPPDATA%\dev.caliper.bench`（只读安装目录自动回落）。

### 校验下载包 SHA-256（PowerShell）
```powershell
Get-FileHash .\Caliper-0.1.0-windows-x86_64-portable.zip -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

---

## 从源码构建与发布打包

### 环境要求
- Windows 10 / 11 (x86_64)
- Visual Studio 2022 MSVC 工具链与 Windows 10/11 SDK（提供 `rc.exe`）
- Rust Stable（`1.95.0+`，edition 2024）
- 可选：[NSIS 3.x](https://nsis.sourceforge.io/)（`winget install NSIS.NSIS`，用于编译 `.exe` 安装包；未安装时打包脚本自动产出便携版 ZIP）

### 初始化 Git Hook 与本地门禁验证
```powershell
# 初始化 Conventional Commits 本地提交校验
powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1

# 运行与 GitHub Actions CI 等价的全量门禁（fmt + --no-default-features + clippy -D warnings + test + 子进程审计 + CLI Smoke + Desktop 构建）
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -CiParity
```

### 一键构建桌面应用与发布产物
```powershell
# 快速构建并启动原生 GPUI Kit 桌面应用
cargo run --profile quick -p caliper-desktop

# 一键产出 Release 便携版 ZIP、NSIS 安装包（检测到 makensis 时）与 SHA256SUMS.txt 至 dist/
powershell -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

### 无头 CLI 常用命令
```powershell
# 查看内置场景与公开参照基线（caliper-ref-2026-v1）
cargo run --release -p caliper-cli -- scenarios
cargo run --release -p caliper-cli -- baselines --all

# 执行快速/完整调优基准测试并打标签
cargo run --release -p caliper-cli -- run --scenario overclock_tuning --label "BIOS 1402 / EXPO 6000" --quick

# 运行持续压力测试（CPU 4 档强度 / GPU / 双烤）
cargo run --release -p caliper-cli -- stress --target cpu --intensity thermal --minutes 10 --label "PTM7950 10m"

# 管理自定义测试套装
cargo run --release -p caliper-cli -- presets list

# 多批次对比、导出多格式报告包与导入外部传感器日志
cargo run --release -p caliper-cli -- list
cargo run --release -p caliper-cli -- compare --all
cargo run --release -p caliper-cli -- export --all --format bundle --lang zh --out .\reports
cargo run --release -p caliper-cli -- import-telemetry --batch latest --argus auto
```

---

## 文档导航

| 文档 | 内容说明 |
| :--- | :--- |
| [AGENTS.md](AGENTS.md) | AI 编程助手统一入口与架构红线 |
| [基准方法论深度调研](docs/research/benchmark-methodology.md) | 行业主流跑分平台机制调研与 Caliper 测试科学性原则 |
| [系统架构设计](docs/architecture/overview.md) | 单向 Crate 分层依赖图、执行管线与 UI 规范 |
| [数据模型规范（Schema v1）](docs/architecture/data-schema.md) | 批次存储格式、硬件指纹与向后兼容性约束 |
| [分阶段迭代开发计划](docs/roadmap/development-plan.md) | M0–M6 里程碑与全部 Work Package 清单 |
| [AI 辅助开发标准工作流](docs/workflow/ai-dev-workflow.md) | 6 步迭代闭环、验证门禁与多 Agent 协作边界 |
| [Conventional Commits 规范](docs/workflow/conventional-commits.md) | 提交格式、Scope 枚举与本地钩子校验 |
| [第三方组件与许可声明](THIRD-PARTY-NOTICES.md) | 依赖清单、PawnIO.Modules 归属与动态加载接口说明 |

---

## 开源许可与第三方归属

- **Caliper 主体代码**：采用 **MIT OR Apache-2.0** 双重许可（详见 [LICENSE-MIT](LICENSE-MIT) 与 [LICENSE-APACHE](LICENSE-APACHE)）。
- **内嵌传感器模块**：内嵌来自官方上游 [namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)（`v0.2.12`）的未修改官方签名模块 `AMDFamily17.bin` 与 `IntelMSR.bin`，遵循 **`LGPL-2.1-or-later`** 许可（许可全文见 [`crates/caliper-telemetry/vendor/pawnio/COPYING`](crates/caliper-telemetry/vendor/pawnio/COPYING)，发行包内位于 `licenses/PawnIO-COPYING`）。Caliper **不内嵌亦不分发** `PawnIO.sys` 内核驱动，仅通过 `DeviceIoControl` 与用户已安装的官方微软签名驱动通信。
- 完整依赖归属与运行时动态接口说明详见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。
