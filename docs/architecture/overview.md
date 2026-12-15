# Caliper 系统架构设计文档

## 1. 设计目标

**Caliper** 是一款面向 Windows 平台的简约、现代、高性能硬件基准测试与调优多批次对比应用，核心解决以下问题：

1. **全硬件一体化**：在一个轻量原生应用内完成 CPU、内存/缓存、GPU、硬盘的标准化性能测试。
2. **场景化驱动**：内置游戏、视频渲染、科学计算、深度学习、超频调优 5 大场景套装，同时支持自由勾选单项组合。
3. **原生多批次图表对比**：以「批次（Batch）」为一等公民，一键将多次调优（如不同 BIOS、EXPO 开关、PBO CO 负压值、换硅脂前后）的结果通过分组柱状图、线程扩展折线图、多维能力雷达图、性能/功耗能效散点图及 Delta% 差异表进行直观对比。
4. **低干扰高性能原生实现**：采用 **Rust + GPUI Kit**（参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)），确保 UI 进程自身内存与 CPU 占用极低，测试期间自动暂停非必要界面重绘，保证跑分精度。

---

## 2. Workspace 模块划分与依赖拓扑

严格遵守**单向无环分层依赖**，所有核心逻辑均可在无图形界面环境下独立编译与单测：

```mermaid
flowchart TD
    Desktop["apps/caliper-desktop<br/>(GPUI Kit 原生桌面 UI + 交互图表)"]
    Cli["crates/caliper-cli<br/>(无头命令行执行器 / AI 自动化入口)"]
    ViewLogic["crates/caliper-view-logic<br/>(纯 Rust 图表数据集 / Delta 对比 / 雷达归一化)"]
    Workloads["crates/caliper-workloads<br/>(CPU / 内存 / GPU / 磁盘原生基准内核)"]
    Telemetry["crates/caliper-telemetry<br/>(硬件指纹 / Windows 传感器 / Argus & HWiNFO 导入)"]
    Core["crates/caliper-core<br/>(领域模型 / 场景注册 / 统计对比引擎 / 批次存储)"]

    Desktop --> ViewLogic
    Desktop --> Workloads
    Desktop --> Telemetry
    Desktop --> Core

    Cli --> ViewLogic
    Cli --> Workloads
    Cli --> Telemetry
    Cli --> Core

    ViewLogic --> Core
    Workloads --> Core
    Telemetry --> Core
```

### 各 Crate 职责边界

| Crate / App | 职责 | 禁止事项 |
| :--- | :--- | :--- |
| `caliper-core` | 领域结构体（`Batch`、`ScenarioProfile`、`WorkloadResult`、`ComparisonReport`）、统计学引擎（Median、TrimmedMean、CV%、几何均值合成、Perf/Watt）、版本化本地持久化存储 | 禁止依赖 UI、OS 图形 API 或具体硬件采集实现 |
| `caliper-workloads` | 各类硬件原生测试内核实现（`Workload` trait）、预热/多轮调度器、防编译器消除、确定性校验器 | 禁止直接操作 UI 状态或硬编码文件路径 |
| `caliper-telemetry` | 硬件环境指纹采集（CPU 型号/核心拓扑、BIOS、内存频率与容量、GPU、存储、电源计划）、测试期遥测采样器、Argus `.hist` / HWiNFO `.csv` 解析器 | 禁止在失败时 panic；缺失传感器必须优雅降级为 `None` |
| `caliper-view-logic` | UI 无关的视图模型与图表投影层：分组柱状图序列、线程扩展折线序列、归一化多维雷达图数据、能效散点图数据、多批次差异矩阵与格式化 | 禁止依赖 `gpui` / `gpui-kit`，确保单测毫秒级运行 |
| `caliper-cli` | 无头 CLI 工具（支持 `scenarios` / `run` / `list` / `compare` / `inspect`），既服务高级用户脚本批跑，也是 AI 迭代验证的主入口 | 不包含业务逻辑，仅编排 Core/Workloads/Telemetry |
| `caliper-desktop` | 基于 `gpui-kit` 的 Windows 现代桌面壳：侧边导航、场景控制台、实时执行视图、多批次交互式图表对比画布、硬件快照对比抽屉 | 复杂计算与统计一律下沉至 `view-logic` 和 `core` |

---

## 3. 核心执行管线设计

### 3.1 单批次执行流（Batch Runner）
1. **Pre-Flight Check（运行前体检）**：
   - 采集 `HardwareFingerprint`（CPU、BIOS、RAM 频率、GPU、电源计划）。
   - 检测当前空闲 CPU 占比，若 > 10% 发出干扰提示（不强制阻断，但记入 `environment_warnings`）。
2. **Workload Dispatch（按场景顺序执行）**：
   - 每个 `Workload` 独立运行：**Warm-up（丢弃）→ `N` 轮迭代（默认 3 轮，快速模式 1 轮，严谨模式 5 轮）→ 校验和验证**。
   - 测试期间由 `TelemetrySampler` 后台线程独立以固定步长（500 ms–1000 ms）记录 CPU/GPU 温度、功耗、有效频率与内存占用，并在该 workload 结束时聚合为 `TelemetrySummary`。
   - 轮次间可选插入 `cooldown_ms` 冷却窗口，避免前一项高热污染后一项分数。
3. **Persistence（原子落盘）**：
   - 以 `<batch_id>.json`（附带可选 `<batch_id>.tel.jsonl`）原子写入本地数据目录（默认便携目录 `<exe_dir>/data`，开发环境共享 `<workspace>/data`，只读目录回退 `%LOCALAPPDATA%\dev.caliper.bench`，CLI 与桌面端均支持 `--data-dir` 与 `CALIPER_DATA_DIR` 覆盖）。

### 3.2 多批次对比算法（Comparison Engine）
- 用户任选 `2..=8` 个批次，并指定其中 1 个作为 **Baseline（基线批次，默认最早或标记为 Stock）**。
- 对齐共同执行的 `workload_id` 与 `scenario_id`，逐项计算：
  - **相对变化率 $\Delta\%$**：
    - `HigherIsBetter`（带宽、GFLOP/s、IOPS、FPS、Score）：$\Delta\% = \frac{V_{\text{target}} - V_{\text{base}}}{V_{\text{base}}} \times 100\%$
    - `LowerIsBetter`（延迟 ns、耗时 s）：$\Delta\% = \frac{V_{\text{base}} - V_{\text{target}}}{V_{\text{base}}} \times 100\%$（正值统一代表“更快/更优”）
  - **统计显著性判定**：若 $|\Delta\%| > 2 \times \sqrt{\text{CV}_{\text{base}}^2 + \text{CV}_{\text{target}}^2}$ 标记为显著提升/回退，否则标记为噪声区间（Noise / Within Margin）。
  - **能效变化**：$\text{Efficiency} = \frac{\text{Score}}{\text{AvgPowerW}}$，直观展示“负压/限功耗后性能几乎不变但能效暴涨”的真实收益。

---

## 4. UI 信息架构与视觉规范（对标 Argus 现代原生美学）

- **视觉语言**：极简暗/亮双主题（跟随 Windows 系统主题）、自绘窗口标题栏（保留原生拖拽/双击最大化/Snap Layouts 与系统控制区）、严格单语一致（简体中文 / English 独立切换且即时生效）、高对比等宽数字与整数分数显示；拒绝游戏风花哨装饰与信息冗余，用语义色彩区分批次（最多 6 组色盲友好色板）与涨跌（绿升 / 红降 / 灰噪声）。
- **四栏式简约主导航**：
  1. **Run（性能测试）**：场景卡片选择（游戏 / 视频渲染 / 科学计算 / 深度学习 / 超频调优 / 自定义）+ 批次标签/调优参数备注输入框（如 `BIOS 1402 | EXPO 6000 | CO -15`）+ 实时进度与单条紧凑遥测状态栏。
  2. **Compare（多批次对比核心页）**：顶部批次多选与 Baseline 切换器；下方支持切换 4 种核心对比图表：
     - **分组柱状对比图（Grouped Bar）**：按子项并排对比各批次得分与 Delta% 标注。
     - **趋势 / 扩展曲线（Line Chart）**：线程扩展曲线（1→32 线程）、缓存延迟阶梯（L1→DRAM）、长时稳态温频曲线。
     - **多维能力雷达图（Radar Chart）**：CPU 单核 / CPU 多核 / 内存带宽 / 内存延迟 / GPU 算力 / 磁盘 I/O 六维归一化对比。
     - **能效与热表现散点图（Perf/Watt & Temp Scatter）**：X 轴平均功耗/最高温度，Y 轴性能得分，一眼找出甜点调优档位。
  3. **Batches（批次库与硬件差异）**：历史批次列表、标签筛选、环境指纹 Diff（自动高亮两批次之间发生变化的 BIOS、内存频率或电源计划）、导入导出 JSON/CSV/Markdown 报告。
  4. **Settings（测试策略与数据源）**：迭代次数、冷却时间、暂存盘目录选择、Argus `.hist` / HWiNFO `.csv` 联动目录设置。
