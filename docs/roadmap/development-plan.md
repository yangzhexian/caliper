# Caliper 分阶段迭代开发计划（Roadmap）

本开发计划采用 **Milestone → Work Package（WP）** 两级拆解，每个 WP 均设计为可在单次 AI 辅助开发会话（1–3 小时）内闭环完成、独立验证并按 Conventional Commits 提交。

---

## 里程碑总览

| 阶段 | 名称 | 核心产出 | 状态 |
| :---: | :--- | :--- | :---: |
| **M0** | 项目初始化与骨架闭环 | Cargo Workspace、调研与架构文档、AI 工作流与 Git 钩子、核心领域模型、首批真实 CPU/内存基准、CLI 执行对比器、GPUI Kit 桌面壳 | ✅ 已完成 |
| **M1** | CPU 与内存基准引擎完善 | 全套 CPU 单/多核/线程扩展/科学计算校验核、缓存层级指针追逐延迟阶梯、跨 CCD 延迟矩阵 | ✅ 已完成 |
| **M2** | 存储 Direct I/O 与 GPU 计算引擎 | Windows 无缓存直通 SSD 测试、基于 `wgpu`（DX12/Vulkan）的 GPU Compute 基准（FP32/FP16 GEMM、显存带宽、PCIe 传输、模拟帧时间） | ✅ 已完成 |
| **M3** | 原生遥测与日志生态融合 | Windows PDH/PCW 逐核频率与功耗采集、NVML/DXGI GPU 传感、时钟拉伸检测、**Argus `.hist` & HWiNFO `.csv` 一键导入关联** | ✅ 已完成 |
| **M4** | GPUI Kit 现代桌面 UI 与多批次图表 | 完整 4 页现代原生界面（Run / Compare / Batches / Settings）、交互式分组柱状图/折线图/雷达图/能效散点图、硬件差异高亮、人工体验验收与打磨 | ✅ 已完成 |
| **M5** | 五大场景化套装与报告中心 | 公开透明参照基线与加权几何均值校准、自定义场景预设编排、Markdown/CSV/HTML/SVG/PNG 对比报告导出与桌面端集成、人工体验验收与打磨 | ✅ 已完成 |
| **M6** | 稳定性工程与 Windows 发布 | 自动化 UI 回归探针、Benchmark 可重复性基准门禁（CV < 2%）、便携 ZIP 与 NSIS 安装包、GitHub Actions CI/Release 自动化流水线 | 🔜 下一阶段 |

---

## 详细工作包拆解（Work Packages）

### M0：项目初始化与最小闭环（已完成）
- [x] **WP-001**：创建 `caliper` Rust Workspace、编译 Profile（`dev` / `quick` / `release`）、`rustfmt.toml`、`clippy.toml`。
- [x] **WP-002**：完成主流性能测试平台深度调研（`docs/research/benchmark-methodology.md`）与架构/数据模型设计。
- [x] **WP-003**：建立 AI 辅助迭代工作流（`AGENTS.md`、`docs/workflow/`）与 Conventional Commits 本地钩子自动校验。
- [x] **WP-004**：实现 `caliper-core`（五大场景注册表、统计聚合、多批次 Delta/显著性/Perf-per-Watt 对比引擎、原子 JSON 批次存储）。
- [x] **WP-005**：实现 `caliper-workloads` 首批真实原生内核（CPU FP64 矩阵计算 + CRC 确定性校验、CPU 单核响应、内存 STREAM Triad 持续带宽、随机指针追逐内存延迟）。
- [x] **WP-006**：实现 `caliper-telemetry`（Windows 硬件环境指纹采集）、`caliper-view-logic`（多批次柱状/折线/雷达/散点数据投影）、`caliper-cli` 完整闭环命令及 `caliper-desktop` GPUI Kit 桌面应用壳。

---

### M1：CPU 与内存深度测试引擎（针对超频/科学计算/双 CCD 深度优化）
- [x] **WP-101** `feat(workloads): add CPU thread-scaling sweep workload`
  - 实现 1 → 2 → 4 → 8 → 16 → LogicalMax 阶梯线程扩展测试（输出 `series_points` 供折线图绘制），自动计算单核/全核加速比与跨 CCD 扩展效率。
- [x] **WP-102** `feat(workloads): add SIMD AVX2/AVX-512 FP64 GEMM and FFT kernels`
  - 通过运行时特性检测（`is_x86_feature_detected!`）提供标量回退 + AVX2/FMA + AVX-512 分发路径，附带解析解/残差校验，直接检测 PBO CO 负压静默算错。
- [x] **WP-103** `feat(workloads): add multi-level cache and memory latency ladder`
  - 扫描工作集 `16 KiB → 64 KiB → 256 KiB → 1 MiB → 8 MiB → 32 MiB → 128 MiB → 256 MiB`（Sattolo 随机环链破除硬件预取），输出 L1/L2/L3/DRAM 延迟阶梯曲线。
- [x] **WP-104** `feat(workloads): add sustained thermal soak mode and compression workload`
  - 新增模拟视频编码/压缩混合多线程负载（LZ4/ZSTD + 整数哈希），支持固定时长（如 3 分钟 / 10 分钟）热稳态循环并计算首尾分钟性能衰减率（Thermal Throttle Index）。
- **M1 验收标准**：在测试机上连续运行 3 批次，单轮 `CV < 2%`，`cargo test --workspace` 100% 通过，CLI 可导出包含线程扩展与缓存延迟曲线的批次 JSON。

---

### M2：存储 Direct I/O 与 GPU 计算引擎
- [x] **WP-201** `feat(workloads): add Windows unbuffered direct I/O storage engine`
  - 使用 Windows `CreateFileW`（`FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`）与扇区对齐缓冲，实现 `Seq1M Q8T1`、`Seq1M Q1T1`、`Rnd4K Q32T16`、`Rnd4K Q1T1`、70/30 混合读写；支持读取吞吐 MB/s、IOPS、P99 延迟（μs），并确保异常退出时自动清理临时测试文件。
- [x] **WP-202** `feat(workloads): add wgpu compute backend for GPU benchmarks`
  - 引入 `wgpu`（优先 DX12，回退 Vulkan）实现跨厂商（NVIDIA / AMD / Intel）GPU 原生计算基准：
    - `gpu.fp32_compute` / `gpu.fp16_gemm`（模拟游戏着色器与 AI Prefill 算力）
    - `gpu.vram_bandwidth`（显存拷贝与 Triad 带宽）
    - `gpu.pcie_transfer`（Host ↔ Device 传输带宽）
    - `gpu.frame_pacing_sim`（多帧渲染时间分布，输出 Avg FPS、1% Low、P99 帧时间）
- [x] **WP-203** `feat(workloads): add simulated LLM decode memory-bound kernel`
  - 模拟本地大模型（如 8B Q4 权重）在 CPU 内存与 GPU 显存上的 Decode 阶段矩阵-向量乘（GEMV），输出可直觉理解的等效 `tok/s`。
- **M2 验收标准**：覆盖 CPU / Memory / GPU / Storage 全部 4 大子系统；GPU 与 SSD 测试均具防缓存/回读校验机制；CLI 支持 `--subsystem` 与 `--storage-dir` 参数。

---

### M3：硬件遥测闭环与 Argus / HWiNFO 生态打通
- [x] **WP-301** `feat(telemetry): add live Windows PDH and per-core clock sampler`
  - 运行基准期间以 500 ms 步长采样逻辑核利用率、PCW 频率、RAPL 整包功耗与内存占用，自动检测 **Clock Stretching**（表显频率 vs 真实吞吐比异常）。
- [x] **WP-302** `feat(telemetry): add NVML and ADL/DXGI GPU telemetry collector`
  - 采集 NVIDIA（NVML）与 AMD/Intel GPU 实时温度、功耗（TBP）、核心频率、显存占用与风扇转速。
- [x] **WP-303** `feat(telemetry): add Argus .hist and HWiNFO .csv importer`
  - 解析 `%LOCALAPPDATA%\dev.argus.taskmanager\history\*.hist`（ARGH v3）与 HWiNFO 导出的 `.CSV` 传感器日志，按时间窗口自动关联到 Caliper 批次，使零特权模式下也能获得完整 CPU 温度/CCD 温差/风扇曲线。
- **M3 验收标准**：每个批次自动附带 `TelemetrySummary` 与可选 `.tel.jsonl`；对比引擎自动计算并展示 **Perf/Watt 能效比**与温差 Delta。

---

### M4：GPUI Kit 现代桌面 UI 与多批次可视化对比
- [x] **WP-401** `feat(desktop): build minimalist navigation shell and scenario runner page`
  - 采用 `gpui-kit` 实现现代暗/亮自适应四栏导航（Run / Compare / Batches / Settings）、五大场景卡片、批次标签/备注编辑、实时执行进度与测试期低开销渲染节流。
- [x] **WP-402** `feat(desktop): implement interactive multi-batch comparison charts`
  - 接入 `caliper-view-logic` 数据投影，基于 `gpui-kit` 图表原语实现：
    - 多批次分组柱状图（含 Baseline 锚定与 Delta% 悬浮 Tooltip）
    - 线程扩展 / 缓存延迟阶梯 / 温频时序多批次叠加折线图
    - 六维硬件能力归一化雷达图
    - 性能 vs 功耗 / 温度能效散点图
- [x] **WP-403** `feat(desktop): add batch library and hardware fingerprint diff drawer`
  - 实现历史批次搜索/标签过滤/重命名/删除，以及选中两批次时的 **Hardware Diff 面板**（红色/琥珀色自动标出 BIOS、内存频率、电源计划等变量差异）。
- [x] **WP-404** `refactor(desktop): polish UI design, custom titlebar, i18n, and UAT fixes`
  - **人工验收反馈与 UI 重构打磨**：修复侧边栏宽度抖动、切换 Base 导致排版变动、雷达图超出视口溢出等问题；将默认数据目录迁移至应用安装目录；新增自绘顶部窗口标题栏与独立中/英语言切换（消除中英混排）；分数 points 统一整数展示；全面精简冗余信息并提升整体视觉层次与现代质感。
- [x] **WP-405** `fix(desktop): simplify titlebar, anchor settings in sidebar footer, and silence startup console`
  - **二轮人工验收细化打磨**：移除标题栏右上角主题切换按钮（统一在设置页切换）与左上角当前模块名（仅保留应用图标与名称）；将「设置」入口移至左侧导航栏底部并移除原有左下角硬件/批次文字；将应用启动及硬件指纹采集时的命令行子进程弹窗改为后台完全静默运行。
- [x] **WP-406** `refactor(telemetry): replace PowerShell fingerprint with native Win32 APIs`
  - **消除安全软件误报（火绒「隐藏执行 PowerShell」）**：彻底移除 `caliper-telemetry` 中的 `powershell.exe` 子进程硬件指纹采集，改用进程内纯原生 Win32 API（SMBIOS `GetSystemFirmwareTable`、注册表、`GetLogicalProcessorInformationEx`、`GetPhysicallyInstalledSystemMemory`、DXGI、SetupAPI、`powrprof`）实现全部 13 项硬件指纹零子进程、零特权、毫秒级采集。
- **M4 验收标准**：应用在 120 FPS 下流畅响应，静止时内存占用 < 80 MB、CPU 占用 < 0.5%；图表交互无卡顿，支持暗/亮主题切换；通过人工试用验收清单并闭环 WP-404 / WP-405 / WP-406 反馈修复（零弹窗、零杀软误报）。

---

### M5：场景化权重校准与报告分享中心
- [x] **WP-501** `feat(core): calibrate reference baselines, scoring transparency, and custom presets`
  - 在 `caliper-core` 建立公开透明、版本化的参照基线注册表（`caliper-ref-2026-v1`）与基线文档，校准全部 20 项活跃负载的 `1000 pts` 锚定值并解决历史批次跨基线对比一致性；实现 `<data_dir>/presets/custom-scenarios.json` 自定义测试套装原子存储与 `caliper-workloads` / `caliper-cli`（`baselines` / `presets` / `run --preset`）全链路。
- [x] **WP-502** `feat(view-logic): add Markdown, CSV, HTML, and SVG/PNG comparison report exporter`
  - 在 `caliper-view-logic` 实现零 UI 依赖的多格式对比报告导出引擎：论坛/Obsidian 友好 Markdown（含硬件差异表、整数分 Delta 表、Perf/Watt 与温差表）、Windows Excel 无乱码 UTF-8 BOM CSV、离线自包含单文件 HTML、4 类纯矢量 SVG 图表及复用 `Cargo.lock` 既有 `resvg`/`tiny-skia`/`fontdb` 的中英双语 2× PNG 栅格化，并在 `caliper-cli` 新增 `export` 子命令支持单格式与一键 Bundle 导出。
- [x] **WP-503** `feat(desktop): integrate custom preset editor and comparison report export center`
  - 将 M5 能力以极简无冗余方式融入 `caliper-desktop`：`Run` 页接入自定义套装选择与轻量编排器（支持基于内置场景克隆/新建/编辑/删除），`Compare` 页接入一键导出报告面板（格式/主题选择、复制 Markdown 至剪贴板、打开导出目录）与基线版本透明度提示，严格维持中/英单语覆盖与低资源占用并通过 M5 实机总验收。
- [x] **WP-504** `refactor(desktop): overhaul run dashboard, stress duration, thermal comparison, and UAT fixes`
  - **M5 人工验收反馈重构与体验升级**：点击开始测试直入实时监控看板（动态展示硬件性能与测试进度）；支持自定义测试轮次与长时间压力测试模式；修复批次库展开右侧抽屉时筛选栏「自定义」按钮溢出裁切；精简全站小字冗余并禁止使用 `·` 拼接不同信息；重构测试场景流程（由用户自主管理预设，新建时从 5 种内置模板或空白自定义）；打通精简的测试→对比链路，补齐 CPU/GPU/主板硬件温度专项对比及长时压测温度/功耗/频率/占比随时间变化曲线。
- [x] **WP-505** `fix(telemetry): remove motherboard temp monitoring and smooth 500ms live dashboard`
  - **二轮实机复验细化修复**：移除易发生断测的主板温度监控链路（采集、看板、对比、报告导出全面收敛至稳定的 CPU / GPU 温度，同时保留 Schema v1 历史批次反序列化兼容）；将实时监控采集与看板展示间隔统一校准为 0.5 s（500 ms），并对实时看板与各维度曲线/读数进行全面平滑展示优化。
- [x] **WP-506** `refactor(desktop): add dedicated CPU/GPU sustained stress test, Argus-style smooth live charts, and compact comparison view`
  - **三轮体验升级**：重构压力测试为专用 CPU / GPU（及双烤）长时间持续高负载拷机（默认 10 min，可选 5 min / 20 min，支持逐位自校验与随时停止保存）；参考 `Ray-lea/Argus` 升级实时监控图表渲染流畅度（独立滞后时钟滚动图层 + 单调三次曲线 + 420 ms 几何 Y 轴缓动 + 隔离 2 Hz KPI 瓦片）；将多批次对比主视图由占空间的柱状图升级为更适合小幅调优波动的紧凑数值矩阵与折线趋势对比视图。
- [x] **WP-507** `perf(workloads): eliminate CPU stress bottleneck, add stress intensity tiers, and add steady-state thermal metrics`
  - **压测满载与热稳态评估升级**：彻底消除 CPU 拷机循环内 128 KiB 堆锁争抢、过频全矩阵校验与跨 CCD 原子伪共享，使 CPU 烤机真实打满 PPT 功耗墙；新增压测强度档位（标准稳态 vs 极限拷机）与更准确的有效频率采样口径；在压测结果与多批次对比中显式输出后 1/3 热稳态均温、稳态功耗与稳态有效频率，支撑 95°C 温墙平台下的精准散热/调优对比。
- [x] **WP-508** `feat(workloads): add peak-thermal and single-CCD hotspot CPU stress tiers, and fix CPU util/active-core clock telemetry`
  - **95°C 温墙复现与遥测口径收官**：新增「全核极限温升（High-PPT L1 旋转核，复现 ~200W / 95°C 全核散热上限）」与「单 CCD 高热流热点（Hotspot，复现日常数值实验与硅脂/PTM7950 接触热阻 95°C 墙）」两类持续 CPU 压测档位；修复 CPU 占比因 PDH `% Processor Utility` 频率折算导致 3.6 GHz 满载误显 83.9% 的问题（改为真实忙碌时间占比）；优化部分核心负载下多核 `APERF` 有效频率聚合，消除空闲休眠核拉低均频导致的时钟拉伸误报。
- [x] **WP-509** `fix(desktop): balance 2x2 stress intensity grid, keep elapsed timer monotonic, and run burn at idle priority`
  - **压测交互与调度体验修复**：将 4 档 CPU 压测强度卡片改为对称 2×2 网格消除「单 CCD 热点」单独占行；为持续压测建立独立单调计时源彻底消除右上角用时与进度条回跳；将 Windows 烤机工作线程调整为 `THREAD_PRIORITY_IDLE` 并禁用前景动态提权，在不损失满载算力与 200 W PPT 的前提下显著消除满载时的鼠标与看板卡顿。
- **M5 验收标准**：全部 20 项活跃负载的参照基线有据可查、五大场景综合分与子项分在同级别硬件上比例协调且兼容历史 v1 批次；CLI 与桌面端均可创建/执行自定义套装，并一键导出可在 Obsidian/GitHub/Excel/浏览器/图片查看器中完美呈现的中英双语多批次报告包；通过 M5 人工验收清单并闭环 WP-504 ~ WP-509 反馈修复。

---

### M6：工程化质量门禁与发布交付
- [ ] **WP-601** `ci: add GitHub Actions workflow for fmt, clippy, test, and commitlint`
  - 建立基于 `windows-latest` 的 GitHub Actions CI 流水线：自动校验 PR/Push 范围内的 Conventional Commits（复用 `scripts/check-commit-msg.ps1`）、Rust 格式（`cargo fmt --check`）、`caliper-view-logic --no-default-features` 检查、全工作区 `clippy -D warnings`、全量单元测试、`caliper-cli` 无头 Smoke 测试以及 `caliper-desktop` 编译验证；同步为本地 `scripts/verify.ps1` 补齐可选 CI 对齐门禁开关并保持既有参数 100% 兼容。
- [ ] **WP-602** `build: package portable ZIP and Windows NSIS installer with release profile`
  - 为 `caliper-desktop` / `caliper-cli` 补齐 Windows 应用图标（`.ico`）、PE 版本资源与高 DPI/UTF-8 清单，梳理双许可与第三方声明（含 PawnIO.Modules `LGPL-2.1-or-later` 归属）；实现 PowerShell 5.1 兼容的一键发布脚本 `scripts/package-release.ps1`、中英双语 Windows NSIS 安装脚本（`installer/windows/caliper.nsi`，支持便携版 ZIP 与标准安装版 `.exe`、`SHA256SUMS.txt` 及卸载保留用户数据选项）、GitHub Actions `release.yml` 自动打包发布流水线，并更新 `README.md` 至当前正式版特性与安装指引。
- [ ] **WP-603** `test: add repeatable benchmark variance regression harness`
  - 构建可重复执行的基准方差与桌面稳定性回归验证套件（纯 Rust 统计判定 + `scripts/bench-regression.ps1` 自动化执行器）：在 `--release` 下连跑多轮核心工作负载，自动核验全部 `VerificationStatus::Passed`、轮内 `CV < 2%`、跨批次中位漂移 `< 2%` 及可选历史基线防退化对比，联动桌面端 `--smoke-compare`、静止内存（`< 80 MB`）/ CPU（`< 0.5%`）与零残留子进程探针，输出 Markdown + Schema v1 JSON 回归报告并沉淀发布前验收清单。
- **M6 验收标准**：GitHub Actions CI 工作流配置语法完整且本地等价门禁 100% 通过；一键产出可独立运行的便携版 ZIP、NSIS 安装脚本与 `SHA256SUMS.txt` 校验文件（在隔离目录验证便携 `<exe_dir>/data` 与只读目录回退 `%LOCALAPPDATA%\dev.caliper.bench`）；`--release` 回归套件实测核心负载全项 `Passed`、`CV < 2%` 且桌面端探针零退化。
