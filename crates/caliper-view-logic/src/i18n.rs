//! UI-agnostic localization layer (WP-404).
//!
//! English source strings double as lookup keys: [`tr`] returns the key itself for
//! [`Lang::En`] and the Simplified Chinese translation for [`Lang::Zh`] (falling back to the key
//! when no translation exists). Domain vocabularies (workloads, subsystems, scenarios, hardware
//! fingerprint fields, telemetry channels) have dedicated helpers so persisted English data never
//! leaks into the Chinese UI.

use caliper_core::{LanguagePreference, ScenarioId, Subsystem};
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

/// Resolved UI language actually used for rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    En,
    Zh,
}

impl Lang {
    /// Resolves a persisted preference against the OS locale (e.g. `zh-CN`, `en-US`).
    pub fn resolve(pref: LanguagePreference, system_locale: Option<&str>) -> Self {
        match pref {
            LanguagePreference::ZhCn => Self::Zh,
            LanguagePreference::En => Self::En,
            LanguagePreference::System => match system_locale {
                Some(loc) if loc.trim().to_ascii_lowercase().starts_with("zh") => Self::Zh,
                _ => Self::En,
            },
        }
    }

    pub fn is_zh(self) -> bool {
        self == Self::Zh
    }
}

/// Native display name of a selectable language (shown identically in both UIs).
pub fn language_native_name(pref: LanguagePreference, lang: Lang) -> &'static str {
    match pref {
        LanguagePreference::System => tr(lang, "Follow System"),
        LanguagePreference::ZhCn => "简体中文",
        LanguagePreference::En => "English",
    }
}

fn zh_table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| ZH_ENTRIES.iter().copied().collect())
}

/// Translates an English source string.
pub fn tr(lang: Lang, key: &str) -> &str {
    match lang {
        Lang::En => key,
        Lang::Zh => zh_table().get(key).copied().unwrap_or(key),
    }
}

/// Returns `true` when `key` has a Simplified Chinese translation.
pub fn has_zh_translation(key: &str) -> bool {
    zh_table().contains_key(key)
}

/// Translates a template and substitutes positional `{0}`, `{1}`, ... placeholders.
///
/// Substitution is a single left-to-right pass over the template, so rendering is linear in the
/// output length with one allocation regardless of the argument count (previously each argument
/// re-scanned and reallocated the whole string).
pub fn trf(lang: Lang, template: &str, args: &[&dyn Display]) -> String {
    substitute_placeholders(tr(lang, template), |idx, out| {
        let Some(arg) = args.get(idx) else {
            return false;
        };
        use std::fmt::Write as _;
        let _ = write!(out, "{arg}");
        true
    })
}

/// Translates a template and substitutes owned string arguments (e.g. deferred [`Notice`] args)
/// without first building a temporary slice of trait objects.
pub fn trf_owned(lang: Lang, template: &str, args: &[String]) -> String {
    substitute_placeholders(tr(lang, template), |idx, out| {
        let Some(arg) = args.get(idx) else {
            return false;
        };
        out.push_str(arg);
        true
    })
}

fn substitute_placeholders(
    template: &str,
    mut push_arg: impl FnMut(usize, &mut String) -> bool,
) -> String {
    if !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let placeholder = after_open.find('}').and_then(|close| {
            let digits = &after_open[..close];
            // Canonical indices only (`0`, `10`), matching the old exact `"{idx}"` replacement.
            let canonical = !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            canonical
                .then(|| digits.parse::<usize>().ok())
                .flatten()
                .map(|idx| (idx, &after_open[close + 1..]))
        });
        match placeholder {
            Some((idx, tail)) => {
                let before = out.len();
                if push_arg(idx, &mut out) {
                    rest = tail;
                } else {
                    out.truncate(before);
                    out.push('{');
                    rest = after_open;
                }
            }
            None => {
                out.push('{');
                rest = after_open;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Formats a points value for display: rounded to the nearest integer (half away from zero),
/// with a localized unit suffix. Underlying data keeps full floating point precision.
pub fn format_points(lang: Lang, value: f64) -> String {
    format!("{} {}", format_points_number(value), tr(lang, "pts"))
}

/// Formats a points value as a bare rounded integer (`1234.6` -> `"1235"`); non-finite -> `"—"`.
pub fn format_points_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let rounded = value.round();
    if rounded == 0.0 {
        "0".to_string()
    } else {
        format!("{rounded:.0}")
    }
}

/// Localized unit symbol (physical units pass through unchanged; `pts` is localized).
pub fn unit_label(lang: Lang, unit_symbol: &str) -> String {
    tr(lang, unit_symbol).to_string()
}

/// Localizes a pre-formatted metric string (replaces trailing `" pts"` with `" 分"` in Chinese
/// while leaving standard physical units such as `GFLOP/s`, `GB/s`, `ns`, `IOPS` untouched).
pub fn localize_display_value(lang: Lang, display_value: &str) -> String {
    if lang == Lang::Zh
        && let Some(prefix) = display_value.strip_suffix(" pts")
    {
        return format!("{prefix} {}", tr(lang, "pts"));
    }
    display_value.to_string()
}

/// Localized subsystem name.
pub fn subsystem_name(lang: Lang, subsystem: Subsystem) -> &'static str {
    tr(lang, subsystem.display_name())
}

/// Localized scenario title.
pub fn scenario_title(lang: Lang, id: ScenarioId) -> &'static str {
    let en = match id {
        ScenarioId::Gaming => "Gaming",
        ScenarioId::VideoRendering => "Video & Content Creation",
        ScenarioId::ScientificComputing => "Scientific Computing",
        ScenarioId::DeepLearning => "Deep Learning & Local AI",
        ScenarioId::OverclockTuning => "Overclock & Tuning",
        ScenarioId::Custom => "Custom",
    };
    tr(lang, en)
}

/// Localized one-line scenario description.
pub fn scenario_description(lang: Lang, id: ScenarioId) -> &'static str {
    let en = match id {
        ScenarioId::Gaming => {
            "Single-thread response, cache latency, GPU shading, frame pacing and SSD asset loading."
        }
        ScenarioId::VideoRendering => {
            "All-core encode throughput, FP64 rendering, memory bandwidth and sequential SSD I/O."
        }
        ScenarioId::ScientificComputing => {
            "FP64 SIMD GEMM and FFT with residual checks, thread scaling, cache and memory."
        }
        ScenarioId::DeepLearning => {
            "GPU FP16 GEMM, LLM decode on GPU and CPU, VRAM and PCIe bandwidth, dataset I/O."
        }
        ScenarioId::OverclockTuning => {
            "Multi-batch A/B for BIOS, EXPO, PBO and cooling changes across CPU, memory and GPU."
        }
        ScenarioId::Custom => "Hand-picked workloads.",
    };
    tr(lang, en)
}

/// Known workload families: `(id prefix without version, English short name)`.
const WORKLOAD_NAMES: &[(&str, &str)] = &[
    ("cpu.scalar_boost", "CPU Single-Core Boost"),
    ("cpu.fp64_gemm_mt", "CPU FP64 GEMM"),
    ("cpu.fft_fp64_mt", "CPU FP64 FFT"),
    ("cpu.thread_scaling", "CPU Thread Scaling"),
    ("cpu.compression_mix", "CPU Compression + Hash"),
    ("cpu.thermal_soak", "CPU Thermal Soak"),
    ("mem.stream_triad", "Memory Bandwidth (Triad)"),
    ("mem.pointer_chase_latency", "Memory Latency"),
    ("mem.cache_latency_ladder", "Cache & Memory Latency Ladder"),
    ("gpu.fp32_compute", "GPU FP32 Compute"),
    ("gpu.fp16_gemm", "GPU FP16 GEMM"),
    ("gpu.vram_bandwidth", "GPU VRAM Bandwidth"),
    ("gpu.pcie_transfer", "PCIe Transfer"),
    ("gpu.frame_pacing_sim", "Frame Pacing Simulation"),
    ("llm.decode_q4_cpu", "LLM Decode 8B Q4 (CPU)"),
    ("llm.decode_q4_gpu", "LLM Decode 8B Q4 (GPU)"),
    ("storage.seq1m_q8t1", "SSD Seq 1M Q8T1"),
    ("storage.seq1m_q1t1", "SSD Seq 1M Q1T1"),
    ("storage.rnd4k_q32t16", "SSD Random 4K Q32T16"),
    ("storage.rnd4k_q1t1", "SSD Random 4K Q1T1"),
    ("storage.mixed_70r30w_4k", "SSD Mixed 4K 70/30"),
    ("telemetry.cpu_temp_c", "CPU Temperature"),
    ("telemetry.cpu_clock_mhz", "CPU Clock"),
    ("telemetry.cpu_power_w", "CPU Package Power"),
    ("telemetry.gpu_temp_c", "GPU Temperature"),
    ("telemetry.gpu_power_w", "GPU Board Power"),
    ("telemetry.cpu_util_pct", "CPU Utilization"),
    ("telemetry.gpu_clock_mhz", "GPU Clock"),
    ("telemetry.gpu_util_pct", "GPU Utilization"),
    ("stress.cpu_burn", "CPU Stress Test"),
    ("stress.cpu_burn_std", "CPU Stress Test (Standard)"),
    ("stress.cpu_burn_max", "CPU Stress Test (Maximum)"),
    ("stress.cpu_burn_thermal", "CPU Stress Test (Peak Thermal)"),
    ("stress.cpu_burn_hotspot", "CPU Stress Test (Hotspot)"),
    ("stress.gpu_burn", "GPU Stress Test"),
    ("stress.cpu_gpu_burn", "CPU + GPU Stress Test"),
];

fn workload_family(workload_id: &str) -> &str {
    match workload_id.rsplit_once('.') {
        Some((family, version))
            if version.len() >= 2
                && version.starts_with('v')
                && version[1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            family
        }
        _ => workload_id,
    }
}

/// Localized concise workload name; unknown workloads fall back to `fallback` (persisted name).
pub fn workload_name<'a>(lang: Lang, workload_id: &str, fallback: &'a str) -> &'a str {
    let family = workload_family(workload_id);
    match WORKLOAD_NAMES.iter().find(|(prefix, _)| *prefix == family) {
        Some((_, en)) => tr(lang, en),
        None => fallback,
    }
}

/// Localized hardware fingerprint field name (from `caliper_core::hardware_fingerprint_entries`).
pub fn hardware_field_name(lang: Lang, field: &str) -> &str {
    tr(lang, field)
}

/// Localized hardware fingerprint value (`unknown` / `n/a` placeholders are translated).
pub fn hardware_value(lang: Lang, value: &str) -> String {
    match value.trim() {
        "unknown" | "" => tr(lang, "unknown").to_string(),
        "n/a" => tr(lang, "n/a").to_string(),
        other => other.to_string(),
    }
}

/// Simplified Chinese translations keyed by the English source string.
static ZH_ENTRIES: &[(&str, &str)] = &[
    // ── Units & generic vocabulary ───────────────────────────────────────────
    ("pts", "分"),
    ("unknown", "未知"),
    ("n/a", "无"),
    ("Baseline", "基准"),
    ("Base", "基准"),
    ("Follow System", "跟随系统"),
    ("Higher is better", "越高越好"),
    ("Lower is better", "越低越好"),
    // ── Subsystems ────────────────────────────────────────────────────────────
    ("CPU", "CPU"),
    ("Memory", "内存"),
    ("GPU", "GPU"),
    ("Storage", "存储"),
    ("System", "系统"),
    // ── Scenarios ─────────────────────────────────────────────────────────────
    ("Gaming", "游戏性能"),
    ("Video & Content Creation", "视频渲染与内容创作"),
    ("Scientific Computing", "科学计算"),
    ("Deep Learning & Local AI", "深度学习与本地大模型"),
    ("Overclock & Tuning", "超频与散热调优"),
    ("Custom", "自定义"),
    (
        "Single-thread response, cache latency, GPU shading, frame pacing and SSD asset loading.",
        "单核响应、缓存延迟、GPU 着色、帧时间与 SSD 资源加载。",
    ),
    (
        "All-core encode throughput, FP64 rendering, memory bandwidth and sequential SSD I/O.",
        "全核编码吞吐、FP64 渲染计算、内存带宽与 SSD 顺序读写。",
    ),
    (
        "FP64 SIMD GEMM and FFT with residual checks, thread scaling, cache and memory.",
        "FP64 SIMD 矩阵与 FFT（含残差校验）、线程扩展、缓存与内存。",
    ),
    (
        "GPU FP16 GEMM, LLM decode on GPU and CPU, VRAM and PCIe bandwidth, dataset I/O.",
        "GPU FP16 矩阵、大模型 GPU/CPU 解码、显存与 PCIe 带宽、数据集读取。",
    ),
    (
        "Multi-batch A/B for BIOS, EXPO, PBO and cooling changes across CPU, memory and GPU.",
        "面向 BIOS / EXPO / PBO 与散热改动的多批次对比，覆盖 CPU、内存与 GPU。",
    ),
    ("Hand-picked workloads.", "自选测试项。"),
    // ── Workloads ─────────────────────────────────────────────────────────────
    ("CPU Single-Core Boost", "CPU 单核睿频"),
    ("CPU FP64 GEMM", "CPU FP64 矩阵乘"),
    ("CPU FP64 FFT", "CPU FP64 FFT"),
    ("CPU Thread Scaling", "CPU 线程扩展"),
    ("CPU Compression + Hash", "CPU 压缩与哈希"),
    ("CPU Thermal Soak", "CPU 持续热稳态"),
    ("Memory Bandwidth (Triad)", "内存带宽（Triad）"),
    ("Memory Latency", "内存延迟"),
    ("Cache & Memory Latency Ladder", "缓存与内存延迟阶梯"),
    ("GPU FP32 Compute", "GPU FP32 算力"),
    ("GPU FP16 GEMM", "GPU FP16 矩阵乘"),
    ("GPU VRAM Bandwidth", "GPU 显存带宽"),
    ("PCIe Transfer", "PCIe 传输带宽"),
    ("Frame Pacing Simulation", "帧时间模拟"),
    ("LLM Decode 8B Q4 (CPU)", "大模型解码 8B Q4（CPU）"),
    ("LLM Decode 8B Q4 (GPU)", "大模型解码 8B Q4（GPU）"),
    ("SSD Seq 1M Q8T1", "SSD 顺序 1M Q8T1"),
    ("SSD Seq 1M Q1T1", "SSD 顺序 1M Q1T1"),
    ("SSD Random 4K Q32T16", "SSD 随机 4K Q32T16"),
    ("SSD Random 4K Q1T1", "SSD 随机 4K Q1T1"),
    ("SSD Mixed 4K 70/30", "SSD 4K 混合读写 70/30"),
    ("CPU Temperature", "CPU 温度"),
    ("CPU Clock", "CPU 频率"),
    ("CPU Package Power", "CPU 封装功耗"),
    ("GPU Temperature", "GPU 温度"),
    ("GPU Board Power", "GPU 板卡功耗"),
    ("CPU Utilization", "CPU 占用率"),
    ("GPU Clock", "GPU 频率"),
    ("GPU Utilization", "GPU 占用率"),
    // ── Capability radar axes ────────────────────────────────────────────────
    ("CPU Single-Core", "CPU 单核"),
    ("CPU Multi-Core", "CPU 多核"),
    ("Memory Bandwidth", "内存带宽"),
    ("GPU Compute", "GPU 算力"),
    ("Storage I/O", "存储 I/O"),
    // ── Hardware fingerprint fields ─────────────────────────────────────────
    ("BIOS", "BIOS"),
    ("RAM Speed (MT/s)", "内存频率（MT/s）"),
    ("RAM Capacity (GiB)", "内存容量（GiB）"),
    ("Power Plan", "电源计划"),
    ("Motherboard", "主板"),
    ("RAM DIMMs", "内存条数"),
    ("OS", "操作系统"),
    // ── Tooltips ──────────────────────────────────────────────────────────────
    ("Raw Value", "原始值"),
    ("Score", "得分"),
    ("Delta vs Baseline", "相对基准"),
    ("CV", "变异系数"),
    ("Perf / Watt", "能效比"),
    ("Avg Power", "平均功耗"),
    ("Peak Temp", "峰值温度"),
    ("CCD Delta", "CCD 温差"),
    ("Clock Health", "频率健康"),
    ("Clock stretching suspected", "疑似时钟拉伸"),
    ("Avg Power (W)", "平均功耗（W）"),
    ("Peak Temp (°C)", "峰值温度（°C）"),
    // ── Run progress & telemetry bar ────────────────────────────────────────
    ("Ready", "就绪"),
    ("Preparing…", "准备中…"),
    ("Completed", "已完成"),
    ("Running {0}", "正在运行 {0}"),
    ("Telemetry off", "遥测已关闭"),
    ("Sampling sensors…", "正在采样传感器…"),
    ("Telemetry captured during runs", "运行期间自动采集遥测"),
    ("RAM", "内存"),
    // ── Navigation & Shell ──────────────────────────────────────────────────
    ("Run", "测试"),
    ("Compare", "对比"),
    ("Batches", "批次库"),
    ("Settings", "设置"),
    ("Switch to light theme", "切换浅色主题"),
    ("Switch to dark theme", "切换深色主题"),
    ("Detecting hardware…", "正在识别硬件…"),
    ("{0} cores / {1} threads", "{0} 核 / {1} 线程"),
    // ── Placeholders & Form Fields ──────────────────────────────────────────
    (
        "e.g. BIOS 1402 | EXPO 6000 | CO -15",
        "例如 BIOS 1402 | EXPO 6000 | CO -15",
    ),
    (
        "e.g. bios:1402, ram:expo6000",
        "例如 bios:1402, ram:expo6000",
    ),
    (
        "Cooling, fan curve, voltage…",
        "散热方案、风扇曲线、电压备注…",
    ),
    ("Default: system temp directory", "默认：系统临时目录"),
    ("e.g. RTX 5070 or Radeon", "例如 RTX 5070 或 Radeon"),
    (
        "Search name, notes, tags, CPU, BIOS…",
        "搜索名称、备注、标签、CPU、BIOS…",
    ),
    ("Batch name", "批次名称"),
    ("Tags", "标签"),
    ("Tags, comma separated", "标签，以逗号分隔"),
    ("Notes", "备注"),
    // ── Run Page ────────────────────────────────────────────────────────────
    ("Run Benchmark", "运行测试"),
    ("Scenario", "测试场景"),
    ("{0} tests", "{0} 项测试"),
    ("Quick mode", "快速模式"),
    ("1 iteration, no cooldown", "单轮迭代、无冷却间隔"),
    ("Live telemetry", "实时遥测"),
    ("Running…", "测试中…"),
    ("Start", "开始测试"),
    ("Composite score", "综合分"),
    ("Test", "测试项"),
    ("Result", "结果"),
    ("Check", "校验"),
    ("{0} run notes", "{0} 条运行提示"),
    ("Compare results", "前往对比"),
    ("{0} (Quick)", "{0}（快速）"),
    ("{0} (Stress {1} min)", "{0}（长时压测 {1} 分钟）"),
    // ── Compare Page & Charts ───────────────────────────────────────────────
    (
        "Run at least two benchmarks to compare tuning results.",
        "至少完成两次测试后即可进行多批次调优对比。",
    ),
    ("Go to Run", "前往测试"),
    ("Sample data", "示例数据"),
    ("Back to my batches", "返回实测批次"),
    ("View sample data", "预览示例数据"),
    ("Hardware diff", "硬件差异"),
    ("Set base", "设为基准"),
    ("{0} / {1} selected", "已选 {0} / {1}"),
    ("Hardware matches the baseline", "硬件环境与基准一致"),
    (
        "{0} hardware fields differ from the baseline",
        "有 {0} 项硬件配置与基准不同",
    ),
    ("{0} possible clock stretching", "检测到 {0} 处疑似时钟拉伸"),
    ("View details", "查看详情"),
    ("Scores", "分数对比"),
    ("Curves", "扩展曲线"),
    ("Radar", "能力雷达"),
    ("Efficiency", "能效散点"),
    (
        "The selected batches share no tests.",
        "所选批次没有共同的测试项。",
    ),
    (
        "No curve or telemetry data in the selected batches.",
        "所选批次暂无曲线或遥测时序数据。",
    ),
    (
        "No power or temperature telemetry in the selected batches.",
        "所选批次暂无功耗或温度遥测数据。",
    ),
    ("Not in baseline", "基准未包含"),
    ("Scaling", "扩展比"),
    ("Decay", "衰减"),
    ("Peak", "峰值"),
    ("Sweet spot", "甜点区间"),
    ("Score vs power / temperature", "得分与功耗 / 温度关系"),
    (
        "No data for this axis. Try the other axis or another test.",
        "该坐标轴暂无数据，请切换坐标轴或其他测试项。",
    ),
    ("Capability radar", "六维能力雷达"),
    (
        "100 = best selected batch per axis",
        "100 = 该维度最高分批次",
    ),
    (
        "At least 3 capability dimensions are needed. Run a broader scenario.",
        "至少需要 3 个硬件能力维度才能绘制雷达图，请运行覆盖更广的测试场景。",
    ),
    ("Leader per axis", "各维度领先"),
    // ── Batches Page ────────────────────────────────────────────────────────
    ("Clear A/B", "清除 A/B"),
    ("Open data folder", "打开数据目录"),
    ("Reload", "刷新"),
    ("Dismiss", "关闭"),
    ("All", "全部"),
    ("{0} of {1}", "显示 {0} / {1}"),
    ("Clear", "清除"),
    (
        "No batches yet. Run a benchmark to capture your first baseline.",
        "暂无本地批次，前往运行一次测试以建立首条基准记录。",
    ),
    ("Preview hardware diff", "预览硬件差异"),
    (
        "No batches match the current filters.",
        "没有符合当前筛选条件的批次。",
    ),
    ("Telemetry", "遥测"),
    ("Use as diff A", "设为差异对比 A"),
    ("Use as diff B", "设为差异对比 B"),
    ("Edit", "编辑"),
    ("Link Argus", "关联 Argus"),
    (
        "Import matching Argus .hist telemetry",
        "导入匹配时间窗的 Argus .hist 遥测",
    ),
    ("Delete", "删除"),
    ("Cancel", "取消"),
    ("Save", "保存"),
    ("This computer", "本机硬件信息"),
    // ── Hardware Diff Drawer ────────────────────────────────────────────────
    ("Changed ({0})", "仅看差异 ({0})"),
    ("All ({0})", "全部 ({0})"),
    (
        "Identical hardware — a controlled A/B comparison.",
        "硬件与环境完全一致，属于受控 A/B 对比。",
    ),
    (
        "{0} of {1} fields differ. Check them before attributing score changes.",
        "{1} 项中有 {0} 项存在差异，归因分数变化前请先核对。",
    ),
    ("Swap A and B", "交换 A / B"),
    ("Close", "关闭"),
    ("No differences.", "无差异。"),
    // ── Settings Page ───────────────────────────────────────────────────────
    ("Dark", "深色"),
    ("Light", "浅色"),
    ("Appearance", "外观"),
    ("Theme", "主题"),
    ("Language", "语言"),
    ("Applies immediately.", "切换后立即生效并自动保存。"),
    ("{0}×", "{0} 轮"),
    ("Benchmark policy", "测试策略"),
    ("Iterations per test", "每项测试迭代次数"),
    ("Cooldown between tests (ms)", "测试项冷却间隔（ms）"),
    ("Quick mode by default", "默认启用快速模式"),
    ("Live telemetry by default", "默认启用实时遥测"),
    ("Data sources", "数据源"),
    ("Storage test scratch folder", "磁盘测试暂存目录"),
    ("GPU adapter filter", "GPU 适配器筛选关键词"),
    ("Argus history folder", "Argus 历史遥测目录"),
    ("Restore defaults", "恢复默认"),
    (
        "Set by the --data-dir launch option.",
        "由启动参数 --data-dir 指定。",
    ),
    (
        "Set by the CALIPER_DATA_DIR environment variable.",
        "由环境变量 CALIPER_DATA_DIR 指定。",
    ),
    (
        "Development build: shared data folder in the workspace.",
        "开发构建：使用工作区共享数据目录。",
    ),
    (
        "Portable: stored next to the application.",
        "便携模式：保存在应用程序所在目录。",
    ),
    (
        "The application folder is read-only, so the user profile folder is used.",
        "应用程序目录不可写，已自动回退至用户目录。",
    ),
    (
        "No writable folder was found, so the temporary folder is used.",
        "未找到可写数据目录，已回退至系统临时目录。",
    ),
    ("Local data", "本地数据目录"),
    ("Config file: {0}", "配置文件：{0}"),
    ("Open folder", "打开目录"),
    ("Previous data folder", "旧版数据目录"),
    (
        "{0} batches found in {1}. Importing copies them; nothing is deleted.",
        "在 {1} 中发现 {0} 个旧批次。导入仅复制文件，不会删除原数据。",
    ),
    ("Import", "导入"),
    // ── Notices & Errors ────────────────────────────────────────────────────
    ("Reloaded {0} batches.", "已重新加载 {0} 个批次。"),
    (
        "Could not read the batch store: {0}",
        "无法读取批次目录：{0}",
    ),
    ("Saved “{0}”.", "已保存“{0}”。"),
    (
        "Batch {0} no longer exists on disk.",
        "批次 {0} 已不在磁盘上。",
    ),
    ("Could not save changes: {0}", "无法保存修改：{0}"),
    ("Deleted “{0}”.", "已删除“{0}”。"),
    ("Could not delete the batch: {0}", "无法删除批次：{0}"),
    ("Could not open {0}: {1}", "无法打开 {0}：{1}"),
    (
        "Imported {0} batches ({1} already present, {2} unreadable).",
        "已导入 {0} 个批次（{1} 个已存在，{2} 个无法读取）。",
    ),
    ("Import failed: {0}", "导入失败：{0}"),
    (
        "Scanning Argus history in {0}…",
        "正在扫描 {0} 中的 Argus 历史日志…",
    ),
    (
        "Linked {0} Argus samples to {1}/{2} tests from {3} files.",
        "已从 {3} 个文件关联 {0} 条 Argus 采样至 {1}/{2} 项测试。",
    ),
    ("Settings saved.", "设置已保存。"),
    ("Defaults restored.", "已恢复默认设置。"),
    (
        "Could not save config.json: {0}",
        "无法保存 config.json：{0}",
    ),
    ("Could not save the batch: {0}", "无法保存批次文件：{0}"),
    (
        "Could not save the telemetry stream: {0}",
        "无法保存遥测流：{0}",
    ),
    (
        "Could not open the batch store: {0}",
        "无法打开批次目录：{0}",
    ),
    (
        "Batch {0} has no valid time window.",
        "批次 {0} 缺少有效时间窗口。",
    ),
    (
        "Argus history not found at {0}. Set the path in Settings.",
        "未在 {0} 找到 Argus 历史日志，可在设置中修改路径。",
    ),
    (
        "No Argus history overlaps this batch ({0} – {1}).",
        "未找到与该批次时间（{0} – {1}）重叠的 Argus 历史日志。",
    ),
    ("Could not parse {0}: {1}", "无法解析 {0}：{1}"),
    (
        "Parsed {0} Argus samples from {1} files, but none overlap the test windows.",
        "已从 {1} 个文件解析 {0} 条 Argus 采样，但均未与测试时间窗口重叠。",
    ),
    (
        "Could not start the benchmark worker: {0}",
        "无法启动测试线程：{0}",
    ),
    (
        "The benchmark worker crashed unexpectedly. Check system stability.",
        "测试线程异常中断，请检查系统超频或稳定性设置。",
    ),
    (
        "Storage scratch path {0} is not a directory.",
        "磁盘暂存路径 {0} 不是目录。",
    ),
    (
        "Could not create storage scratch directory {0}: {1}",
        "无法创建磁盘暂存目录 {0}：{1}",
    ),
    // ── Report Export (WP-502) ──────────────────────────────────────────────
    (
        "Caliper Benchmark Comparison Report",
        "Caliper 硬件基准对比报告",
    ),
    ("Generated At", "生成时间"),
    ("Scenario / Preset", "场景 / 预设"),
    ("Baseline Version", "参照基线版本"),
    ("Reference Platform", "参照硬件规格"),
    ("Baseline Anchor", "基准锚点批次"),
    ("Compared Batches", "对比批次数"),
    (
        "1000 pts = Mainstream 8C/16T AVX2 CPU (~5.0 GHz), DDR5-5600 CL36, 200W dGPU (~22 TFLOP/s), PCIe 4.0 x4 NVMe SSD",
        "1000 分锚点 = 主流 8C/16T AVX2 CPU（~5.0 GHz）、双通道 DDR5-5600 CL36、主流 200W 独显（~22 TFLOP/s）、PCIe 4.0 x4 NVMe SSD",
    ),
    ("Alerts & Advisories", "告警与一致性提示"),
    (
        "Cross-baseline recomputation: compared batches use different baseline versions ({0}). All scores, composite scores, and Perf/Watt were recomputed from raw physical measurements under '{1}'.",
        "跨基线重算提醒：对比批次使用了不同的参照基线版本（{0}），本次报告中的单项得分、综合分与能效比已统一基于原始物理测量值按「{1}」重新计算。",
    ),
    (
        "Clock stretching suspected in [{0}] on {1}.",
        "疑似时钟拉伸：批次「{0}」在 {1} 上可能存在表显频率虚高或有效频率偏低。",
    ),
    (
        "High run-to-run variance in [{0}] on {1} (CV {2}% > 2.5%).",
        "测试波动偏高：批次「{0}」在 {1} 上的变异系数为 {2}%（高于 2.5%）。",
    ),
    (
        "Deterministic verification failed in [{0}] on {1} (expected {2}, actual {3}).",
        "确定性校验失败：批次「{0}」在 {1} 上计算结果异常（期望 {2}，实测 {3}）。",
    ),
    ("Batch Overview & Composite Scores", "批次总览与综合分对比"),
    ("Batch", "批次"),
    ("Composite Score", "综合分"),
    ("Delta", "变化率"),
    ("Hardware Environment Diff", "硬件环境差异对比"),
    ("Target Batch", "目标批次"),
    ("Severity", "级别"),
    ("Field", "配置项"),
    ("Baseline Value", "基准值"),
    ("Target Value", "目标值"),
    ("Critical", "关键差异"),
    ("Warning", "警告"),
    ("Error", "错误"),
    ("Notice", "提示"),
    ("Minor Diff", "一般差异"),
    ("Controlled A/B Valid", "受控 A/B 有效"),
    (
        "All 10 hardware and system environment fingerprint fields match identically across compared batches — controlled A/B comparison valid.",
        "所有对比批次的 10 项硬件与系统环境指纹完全一致，受控 A/B 对比有效。",
    ),
    ("Shared Hardware Profile", "共同硬件环境"),
    ("Per-Workload Benchmark Results", "分项基准成绩对比"),
    ("Subsystem", "子系统"),
    ("Workload", "测试项"),
    ("Verification", "校验状态"),
    ("Pass", "通过"),
    ("Fail", "失败"),
    ("N/A", "不适用"),
    ("Efficiency & Thermal Comparison", "能效与热表现对比"),
    ("Perf / Watt Delta", "能效比变化"),
    ("Temp Delta", "峰值温差"),
    ("CCD Temp Delta", "双 CCD 温差"),
    ("Visual Charts", "可视化图表"),
    ("Normalized Benchmark Scores", "分项基准得分对比"),
    ("Baseline anchor: {0}", "基准锚点：{0}"),
    ("Legacy / Unversioned", "历史未标注"),
    ("Yes", "是"),
    ("No", "否"),
    ("Batch ID", "批次 ID"),
    ("Batch Label", "批次名称"),
    ("Is Baseline", "是否基准"),
    ("Workload ID", "工作负载 ID"),
    ("Workload Name", "测试项名称"),
    ("Unit", "单位"),
    ("Normalized Score (Int)", "归一化得分（整数）"),
    ("Delta (%)", "相对基准变化（%）"),
    ("CV (%)", "变异系数（%）"),
    ("Perf / Watt (pts/W)", "能效比（分/W）"),
    ("Perf / Watt Delta (%)", "能效比变化（%）"),
    ("Peak Temp Delta (°C)", "峰值温差（°C）"),
    ("CCD Temp Delta (°C)", "双 CCD 温差（°C）"),
    ("Clock Stretching Suspect", "疑似时钟拉伸"),
    ("Efficiency & Thermal Scatter", "能效与热表现散点图"),
    ("Normalized Score", "归一化得分"),
    (
        "Sweet Spot: Higher Score, Lower Power",
        "高能效甜点方向：更高得分、更低功耗",
    ),
    (
        "Sweet Spot: Higher Score, Lower Temp",
        "高能效甜点方向：更高得分、更低温度",
    ),
    ("Curve Comparison", "多批次曲线对比"),
    ("Telemetry Timeline", "遥测时序曲线"),
    ("CPU Package Temperature Timeline", "CPU 封装温度时序"),
    (
        "CPU Effective / Reported Clock Timeline",
        "CPU 有效 / 表显频率时序",
    ),
    ("CPU Package Power Timeline", "CPU 封装功耗时序"),
    ("GPU Core Temperature Timeline", "GPU 核心温度时序"),
    ("GPU Board Power Timeline", "GPU 板卡功耗时序"),
    ("Elapsed Time (s)", "运行时间（秒）"),
    ("Elapsed Time", "运行时间"),
    ("Generated by Caliper", "由 Caliper 硬件基准工具生成"),
    // ── Custom Preset Editor & Desktop Export Center (WP-503) ───────────────
    ("New preset", "新建预设"),
    ("Custom presets", "自定义预设"),
    ("Clone as custom preset", "克隆为自定义预设"),
    ("Edit preset", "编辑预设"),
    ("Delete preset", "删除预设"),
    ("New custom preset", "新建自定义预设"),
    ("Edit custom preset", "编辑自定义预设"),
    ("Start from scenario", "从内置场景克隆模板"),
    ("Preset name", "预设名称"),
    ("e.g. Daily CPU + Memory Tuning", "例如 日常 CPU + 内存调优"),
    ("Description (optional)", "简介（可选）"),
    ("Short note about this preset…", "简要说明此预设的用途…"),
    ("Iterations", "迭代次数"),
    ("Cooldown (ms)", "冷却（ms）"),
    ("Soak duration (s)", "热浸泡时长（秒）"),
    ("Default", "默认"),
    ("Workloads", "测试负载"),
    ("{0} selected", "已选 {0} 项"),
    ("Equal weights", "均分权重"),
    ("Decrease weight", "降低权重"),
    ("Increase weight", "提高权重"),
    ("Save preset", "保存预设"),
    ("{0} (Copy)", "{0}（副本）"),
    ("{0} (Copy {1})", "{0}（副本 {1}）"),
    ("Soak {0}s", "浸泡 {0} 秒"),
    ("Preset name cannot be empty.", "预设名称不能为空。"),
    (
        "A preset named “{0}” already exists.",
        "名为“{0}”的预设已存在。",
    ),
    (
        "Select at least one test workload.",
        "请至少选择 1 项测试负载。",
    ),
    (
        "Weight for {0} must be greater than 0.",
        "{0} 的权重必须大于 0。",
    ),
    (
        "Iterations must be between 1 and 20.",
        "迭代次数须在 1 到 20 之间。",
    ),
    (
        "Cooldown must be between 0 and 60000 ms.",
        "冷却间隔须在 0 到 60000 ms 之间。",
    ),
    (
        "Soak duration must be between 1 and 86400 seconds.",
        "热浸泡时长须在 1 到 86400 秒之间。",
    ),
    ("Saved preset “{0}”.", "已保存预设“{0}”。"),
    ("Cloned preset “{0}”.", "已克隆预设“{0}”。"),
    ("Deleted preset “{0}”.", "已删除预设“{0}”。"),
    ("Could not save preset: {0}", "无法保存预设：{0}"),
    ("Could not clone preset: {0}", "无法克隆预设：{0}"),
    ("Could not delete preset: {0}", "无法删除预设：{0}"),
    (
        "Selected preset is no longer available.",
        "所选自定义预设已不存在。",
    ),
    // ── Export Drawer & Baseline Transparency (WP-503) ──────────────────────
    ("Export", "导出报告"),
    ("Export report", "导出对比报告"),
    ("Format", "导出格式"),
    ("Full bundle", "完整报告包"),
    ("Markdown (.md)", "Markdown (.md)"),
    ("HTML (.html)", "HTML (.html)"),
    ("CSV (.csv)", "CSV (.csv)"),
    ("PNG charts (.png)", "PNG 图表 (.png)"),
    ("SVG charts (.svg)", "SVG 图表 (.svg)"),
    (
        "Markdown, offline HTML, CSV, plus SVG and 2× PNG charts.",
        "包含 Markdown、离线 HTML、CSV 及全部 SVG 与 2× PNG 图表。",
    ),
    (
        "Forum and Obsidian friendly Markdown tables.",
        "适合论坛发帖与 Obsidian 归档的 Markdown 表格报告。",
    ),
    (
        "Self-contained offline HTML report with inline charts.",
        "离线自包含单文件 HTML 报告，内置矢量图表。",
    ),
    (
        "Excel-friendly UTF-8 BOM CSV spreadsheet.",
        "兼容 Windows Excel 的 UTF-8 BOM 表格数据。",
    ),
    (
        "High-DPI 2× raster PNG charts for sharing.",
        "高清 2× PNG 栅格图表，适合直接发图分享。",
    ),
    (
        "Scalable pure-vector SVG chart files.",
        "可无损缩放的纯矢量 SVG 图表文件。",
    ),
    ("Follow app", "跟随应用"),
    ("Report title (optional)", "报告标题（可选）"),
    ("Auto-generated title", "留空自动生成"),
    ("Include telemetry timeline charts", "附带遥测时序图"),
    (
        "No telemetry stream data in selected batches.",
        "所选批次暂无遥测时序流数据。",
    ),
    ("Copy Markdown", "复制 Markdown"),
    ("Export to disk", "导出到磁盘"),
    ("Exporting…", "正在导出…"),
    (
        "Markdown copied to clipboard.",
        "已将 Markdown 报告复制到剪贴板。",
    ),
    ("Export failed: {0}", "导出失败：{0}"),
    ("{0} files exported ({1})", "已导出 {0} 个文件（{1}）"),
    ("1 file exported ({0})", "已导出 1 个文件（{0}）"),
    ("Open export folder", "打开导出目录"),
    ("{0} batches", "{0} 个批次"),
    ("Scoring baseline: {0}", "评分参照基线：{0}"),
    (
        "Mixed baselines ({0}) — unified under {1} from raw measurements.",
        "批次基线版本混用（{0}），已基于原始物理值按 {1} 统一重算。",
    ),
    ("Unified under {0}", "已按 {0} 统一重算"),
    ("Reference baseline", "参照基线"),
    ("1000 pts anchor", "1000 分参照锚点"),
    // ── Run dashboard, run strategies, presets, thermals (WP-504) ───────────────
    ("Pass {0}", "第 {0} 轮"),
    ("Remaining {0}", "剩余 {0}"),
    ("Quick pass", "快速单轮"),
    ("{0} rounds per test", "每项 {0} 轮"),
    ("Stress test {0} min", "长时压测 {0} 分钟"),
    ("Temperature", "温度"),
    ("Power", "功耗"),
    ("Clock", "频率"),
    ("Utilization", "占用率"),
    ("CPU Temp", "CPU 温度"),
    ("CPU Power", "CPU 功耗"),
    ("CPU Usage", "CPU 占用率"),
    ("GPU Temp", "GPU 温度"),
    ("GPU Power", "GPU 功耗"),
    ("GPU Usage", "GPU 占用率"),
    ("CPU Utilization Timeline", "CPU 占用率时序"),
    ("GPU Core Clock Timeline", "GPU 核心频率时序"),
    ("GPU Utilization Timeline", "GPU 占用率时序"),
    (
        "No CPU temperature sensor was readable. Run as administrator with PawnIO, enable HWiNFO Shared Memory, or link Argus/HWiNFO logs.",
        "未读取到 CPU 温度传感器，可以管理员身份运行并启用 PawnIO、开启 HWiNFO 共享内存，或关联 Argus/HWiNFO 日志。",
    ),
    (
        "No GPU temperature was reported by this adapter. Enable HWiNFO Shared Memory or link Argus/HWiNFO logs.",
        "该显卡未上报温度，可开启 HWiNFO 共享内存或关联 Argus/HWiNFO 日志补全。",
    ),
    ("Based on {0}", "基于{0}模板"),
    ("My presets", "我的预设"),
    (
        "Create a preset to start. Pick a built-in template or start from scratch.",
        "先创建一个测试预设：可基于内置模板，或从零开始自定义。",
    ),
    ("Blank preset", "空白预设"),
    (
        "Start from scratch and pick tests yourself.",
        "从零开始，自行挑选测试项。",
    ),
    ("Choose a template", "选择模板"),
    (
        "Start from a built-in template or a blank preset.",
        "基于内置场景模板创建，或从空白预设开始。",
    ),
    ("Back", "返回"),
    ("Run mode", "运行模式"),
    ("Standard", "标准"),
    ("Custom rounds", "自定义轮次"),
    ("Stress test", "压力测试"),
    ("Rounds per test", "每项测试轮次"),
    ("Duration (min)", "压测时长（分钟）"),
    ("Enter 1 to 50 rounds.", "请输入 1 到 50 之间的轮次。"),
    ("Enter 1 to 480 minutes.", "请输入 1 到 480 之间的分钟数。"),
    (
        "One measured round per test with lighter workloads for a fast sanity check.",
        "每项测试仅 1 轮且使用较轻负载，用于快速自检。",
    ),
    (
        "Uses the preset's own rounds and cooldown.",
        "使用预设自带的轮次与冷却间隔。",
    ),
    (
        "More rounds reduce noise and reveal run-to-run drift.",
        "增加轮次可降低波动，并暴露多次运行间的漂移。",
    ),
    (
        "Loops the whole preset with no cooldown until time runs out, exposing heat soak and sustained clocks.",
        "无冷却间隔循环运行整套预设直至时间结束，充分暴露蓄热与稳态降频。",
    ),
    ("{0} min", "{0} 分钟"),
    (
        "Select or create a preset first.",
        "请先选择或创建一个预设。",
    ),
    ("Stop", "停止"),
    ("Stopping…", "正在停止…"),
    ("Back to setup", "返回配置"),
    ("Compare with previous", "与上次对比"),
    ("Open in Compare", "在对比中查看"),
    ("Live sensors", "实时传感器"),
    ("Peak {0}", "峰值 {0}"),
    ("No sensor", "无传感器"),
    (
        "Live telemetry is off for this run.",
        "本次运行未开启实时遥测。",
    ),
    (
        "Waiting for the first sensor sample…",
        "正在等待首个传感器采样…",
    ),
    (
        "Run stopped. Nothing was saved because not every test finished.",
        "测试已停止，因部分测试未完成，本次结果未保存。",
    ),
    (
        "Stress test stopped early. The completed passes were saved.",
        "长时压测已提前停止，已完成的轮次已保存。",
    ),
    ("Thermals", "温度对比"),
    ("Hardware temperatures", "硬件温度"),
    (
        "Peak and average per batch. Lower is better.",
        "各批次峰值与平均温度，越低越好。",
    ),
    ("Avg {0}", "均值 {0}"),
    ("Sensor timeline", "传感器时序"),
    (
        "No data for this sensor in the selected batches.",
        "所选批次暂无该传感器数据。",
    ),
    // ── Report thermal monitoring & Opt-in Administrator Elevation ──────────
    ("Hardware Temperature Monitoring", "硬件温度监控对比"),
    ("Hardware Temperature Comparison", "硬件温度对比"),
    ("Component", "硬件部件"),
    ("Avg Temp (°C)", "平均温度（°C）"),
    ("Peak Delta", "峰值温差"),
    ("Avg Delta", "均温差"),
    ("Data Source", "数据来源"),
    ("Telemetry Stream", "遥测时序流"),
    ("Workload Summary", "测试汇总"),
    ("Permissions", "权限"),
    ("Privilege level", "当前权限"),
    ("Administrator", "管理员"),
    ("Standard user", "标准用户"),
    ("Restart as administrator", "以管理员身份重启"),
    ("Run as administrator on startup", "启动时以管理员身份运行"),
    (
        "Prompts for Windows UAC automatically when Caliper starts.",
        "Caliper 启动时自动请求 Windows 管理员权限（UAC）。",
    ),
    (
        "Administrator access active. Hardware thermal sensors (ACPI, HWiNFO Shared Memory, LibreHardwareMonitor) are enabled.",
        "当前已具备管理员权限，已启用 ACPI、HWiNFO 共享内存与 LibreHardwareMonitor 硬件温度采集。",
    ),
    (
        "Running as standard user. Elevate to unlock ACPI and shared-memory CPU temperature sensors.",
        "当前以标准用户运行，提权后可解锁 ACPI 与共享内存中的 CPU 温度传感器。",
    ),
    (
        "Elevate to read ACPI and shared-memory CPU temperature sensors.",
        "以管理员身份运行可读取 ACPI 及共享内存中的 CPU 温度传感器。",
    ),
    (
        "Administrator launch enabled. Restart as administrator to apply now.",
        "已开启启动时以管理员身份运行，可点击“以管理员身份重启”立即生效。",
    ),
    (
        "Will launch as administrator on startup.",
        "下次启动时将自动以管理员身份运行。",
    ),
    (
        "Startup administrator elevation disabled.",
        "已关闭启动时自动以管理员身份运行。",
    ),
    (
        "Already running as administrator.",
        "当前已以管理员身份运行。",
    ),
    (
        "Stop the active benchmark before restarting as administrator.",
        "请先停止当前进行中的测试，再以管理员身份重启。",
    ),
    (
        "Administrator elevation was cancelled.",
        "已取消管理员权限提升。",
    ),
    (
        "Could not restart as administrator: {0}",
        "无法以管理员身份重启：{0}",
    ),
    ("Run as administrator", "以管理员身份运行"),
    (
        "Triggers Windows UAC immediately and keeps administrator elevation on startup.",
        "开启后立即触发 Windows 管理员授权（UAC），并在后续启动时保持管理员权限。",
    ),
    ("Waiting for Windows UAC…", "等待 Windows 管理员授权…"),
    ("Kernel sensor driver (PawnIO)", "内核传感器驱动（PawnIO）"),
    ("PawnIO v{0}.{1}.{2} active", "PawnIO v{0}.{1}.{2} 已就绪"),
    ("Installed (needs admin)", "已安装（需管理员权限）"),
    ("Driver stopped", "驱动未运行"),
    ("Not installed", "未安装"),
    (
        "Direct CPU temperature, package power, and CCD delta sensors are active.",
        "已启用 CPU 温度、封装功耗与双 CCD 温差硬件直采。",
    ),
    (
        "PawnIO driver is installed. Elevate as administrator to read live CPU temperatures.",
        "已检测到 PawnIO 驱动，提升为管理员权限后即可实时读取 CPU 温度。",
    ),
    (
        "Install the official signed PawnIO driver (same as Argus) to read CPU temperatures directly.",
        "安装官方签名 PawnIO 驱动（与 Argus 一致）后，即可直采 CPU 温度。",
    ),
    (
        "PawnIO service is registered but not running. Repair or reinstall PawnIO to enable direct sensors.",
        "PawnIO 驱动服务未运行，请修复或重新安装 PawnIO 以启用硬件直采。",
    ),
    ("Download PawnIO", "获取 PawnIO"),
    ("Refresh", "刷新状态"),
    ("Could not open link: {0}", "无法打开链接：{0}"),
    // ── Dedicated stress test, smooth live chart, compact comparison (WP-506) ──────
    ("CPU + GPU", "CPU + GPU"),
    ("CPU Stress Test", "CPU 压力测试"),
    ("GPU Stress Test", "GPU 压力测试"),
    ("CPU + GPU Stress Test", "CPU + GPU 压力测试"),
    ("{0} stress test", "{0} 压力测试"),
    ("{0} stress test {1} min", "{0} 压力测试 {1} 分钟"),
    ("Stress target", "压测对象"),
    (
        "Keeps the CPU, the GPU, or both at continuous full load with bit-exact self-checks to validate cooling and overclock stability.",
        "以逐位自校验的持续满载负载单烤 CPU、单烤 GPU 或双烤，验证散热性能与超频稳定性。",
    ),
    (
        "All-core FP64 DGEMM burn on every logical processor.",
        "全部逻辑核心持续满载 FP64 DGEMM 烤机。",
    ),
    (
        "Continuous FP32 FMA compute burn on the GPU.",
        "GPU 持续满载 FP32 FMA 计算烤机。",
    ),
    (
        "CPU and GPU at full load together for worst-case heat and power.",
        "CPU 与 GPU 同时满载，模拟最严苛的发热与供电工况。",
    ),
    ("Start stress test", "开始压力测试"),
    ("Throughput", "吞吐"),
    ("Errors {0}", "错误 {0}"),
    ("No errors", "无错误"),
    ("Checks {0}", "校验 {0} 次"),
    ("GPU unavailable", "GPU 不可用"),
    (
        "Stress test stopped early. The recorded data was saved.",
        "压力测试已提前停止，已记录的数据已保存。",
    ),
    (
        "Stress test found {0} computation errors. The system is not stable at these settings.",
        "压力测试发现 {0} 处计算错误，当前设置下系统不稳定。",
    ),
    (
        "Stress test passed with zero computation errors.",
        "压力测试通过，全程零计算错误。",
    ),
    (
        "Stress test produced no data. Nothing was saved.",
        "压力测试未产生数据，本次未保存。",
    ),
    ("Values", "数值"),
    ("Trend", "趋势"),
    ("Overview", "总览"),
    ("Peak temp", "峰值温度"),
    ("Avg power", "平均功耗"),
    ("Perf per watt", "能效比"),
    ("Peak CPU temp", "CPU 峰值温度"),
    ("Peak GPU temp", "GPU 峰值温度"),
    ("Avg CPU power", "CPU 平均功耗"),
    ("Avg GPU power", "GPU 平均功耗"),
    ("Checks passed", "校验通过"),
    ("Score change", "分数变化"),
    ("Peak temperature", "峰值温度"),
    ("Average power", "平均功耗"),
    ("Score change vs baseline", "相对基准的分数变化"),
    (
        "Changes versus the base batch. Green is better, red is worse.",
        "相对基准批次的变化：绿色更优，红色变差。",
    ),
    (
        "Each point is one batch, in selection order.",
        "每个点代表一个批次，按选择顺序排列。",
    ),
    (
        "No data for this metric in the selected batches.",
        "所选批次暂无该指标数据。",
    ),
    (
        "No trend data in the selected batches.",
        "所选批次暂无可对比的趋势数据。",
    ),
    ("CPU {0} GFLOP/s", "CPU {0} GFLOP/s"),
    ("GPU {0} TFLOP/s", "GPU {0} TFLOP/s"),
    // ── Stress intensity tiers & final-1/3 steady-state thermal metrics (WP-507 / WP-508) ──
    ("CPU Stress Test (Standard)", "CPU 压力测试（标准稳态）"),
    ("CPU Stress Test (Maximum)", "CPU 压力测试（极限拷机）"),
    (
        "CPU Stress Test (Peak Thermal)",
        "CPU 压力测试（全核极限温升）",
    ),
    ("CPU Stress Test (Hotspot)", "CPU 压力测试（单 CCD 热点）"),
    ("Standard steady", "标准稳态"),
    ("Maximum burn", "极限拷机"),
    ("Peak thermal", "全核极限温升"),
    ("Single-CCD hotspot", "单 CCD 热点"),
    ("CPU intensity", "CPU 压测强度"),
    (
        "Sustained FP64 SIMD burn with continuous self-checks.",
        "持续 FP64 SIMD 满载拷机并实时自校验。",
    ),
    (
        "Heavy AVX2 all-core load for cooler, thermal paste, and fan-curve comparisons.",
        "重度 AVX2 全核稳态负载，适合风冷、水冷与硅脂横向散热对比，不易开机即撞死温墙。",
    ),
    (
        "Widest SIMD (AVX-512) FMA burn to saturate PPT limits and validate overclock stability.",
        "启用平台最宽指令集（如 AVX-512）满宽 FMA 极限拷机，压榨电流墙并检验 PBO/超频稳定性。",
    ),
    (
        "All-core L1-resident SIMD rotation saturating PPT ceiling to test 95 °C full-core cooling capacity.",
        "全核 L1 驻留 SIMD 旋转核持续吃满 PPT 功耗上限，稳定复现 95 °C 全核散热解热上限。",
    ),
    (
        "Concentrated single-CCD L1 rotation at high boost voltage for 95 °C hotspot and thermal-interface testing.",
        "负载集中于单 CCD 物理核维持高 Boost 电压与热流密度，精准复现 95 °C 热点与硅脂/相变片接触热阻差异。",
    ),
    ("{0} stress test ({1})", "{0} 压力测试（{1}）"),
    (
        "{0} stress test ({1}) {2} min",
        "{0} 压力测试（{1}）{2} 分钟",
    ),
    ("Steady state (final 1/3)", "热稳态指标（后 1/3 窗口）"),
    (
        "Steady-State Thermal Balance (Final 1/3)",
        "热稳态平衡对比（后 1/3 时间窗）",
    ),
    ("Steady temp", "稳态均温"),
    ("Steady power", "稳态功耗"),
    ("Steady eff. clock", "稳态有效频率"),
    ("Steady clock", "稳态频率"),
    ("Throughput decay (TTI)", "吞吐衰减率（TTI）"),
    ("Steady Temp (final 1/3)", "稳态均温（后 1/3）"),
    ("Steady Power (final 1/3)", "稳态功耗（后 1/3）"),
    ("Steady Eff. Clock (final 1/3)", "稳态有效频率（后 1/3）"),
    ("Throughput Decay (TTI)", "吞吐衰减率（TTI）"),
    ("Steady CPU temp (final 1/3)", "CPU 稳态均温（后 1/3）"),
    ("Steady GPU temp (final 1/3)", "GPU 稳态均温（后 1/3）"),
    ("Steady CPU power (final 1/3)", "CPU 稳态功耗（后 1/3）"),
    ("Steady GPU power (final 1/3)", "GPU 稳态功耗（后 1/3）"),
    (
        "Steady CPU eff. clock (final 1/3)",
        "CPU 稳态有效频率（后 1/3）",
    ),
    ("Steady GPU clock (final 1/3)", "GPU 稳态频率（后 1/3）"),
    ("CPU throughput decay (TTI)", "CPU 吞吐衰减率（TTI）"),
    ("GPU throughput decay (TTI)", "GPU 吞吐衰减率（TTI）"),
    ("CCD temp delta", "双 CCD 温差"),
    ("Steady Temp (°C)", "稳态均温（°C）"),
    ("Steady Temp Delta", "稳态温差"),
    ("Steady Power (W)", "稳态功耗（W）"),
    ("Steady Power Delta", "稳态功耗差"),
    ("Steady Eff. Clock (MHz)", "稳态有效频率（MHz）"),
    ("Clock Delta", "稳态频率差"),
    ("TTI (%)", "吞吐衰减率（%）"),
    ("TTI Delta", "衰减率差"),
    (
        "Final-1/3 thermal equilibrium metrics separate cooler and undervolt gains even at a 95 °C thermal wall.",
        "基于后 1/3 热平衡窗口统计稳态均温、功耗与有效频率，即使同撞 95 °C 温墙也能清晰量化散热与降压收益。",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn resolves_language_preference_against_system_locale() {
        assert_eq!(
            Lang::resolve(LanguagePreference::ZhCn, Some("en-US")),
            Lang::Zh
        );
        assert_eq!(
            Lang::resolve(LanguagePreference::En, Some("zh-CN")),
            Lang::En
        );
        assert_eq!(
            Lang::resolve(LanguagePreference::System, Some("zh-CN")),
            Lang::Zh
        );
        assert_eq!(
            Lang::resolve(LanguagePreference::System, Some("ZH-hans")),
            Lang::Zh
        );
        assert_eq!(
            Lang::resolve(LanguagePreference::System, Some("en-GB")),
            Lang::En
        );
        assert_eq!(
            Lang::resolve(LanguagePreference::System, Some("ja-JP")),
            Lang::En
        );
        assert_eq!(Lang::resolve(LanguagePreference::System, None), Lang::En);
    }

    #[test]
    fn no_middle_dot_separator_in_translations_or_view_sources() {
        const DOT: char = '\u{00B7}';
        for (en, zh) in ZH_ENTRIES {
            assert!(!en.contains(DOT), "middle dot in key: {en}");
            assert!(!zh.contains(DOT), "middle dot in translation of: {en}");
        }
        let sources: [(&str, &str); 18] = [
            ("i18n.rs", include_str!("i18n.rs")),
            ("lib.rs", include_str!("lib.rs")),
            ("runtime.rs", include_str!("runtime.rs")),
            ("presets.rs", include_str!("presets.rs")),
            ("batches.rs", include_str!("batches.rs")),
            ("dashboard.rs", include_str!("dashboard.rs")),
            ("thermal.rs", include_str!("thermal.rs")),
            (
                "telemetry_timeline.rs",
                include_str!("telemetry_timeline.rs"),
            ),
            ("chart_helpers.rs", include_str!("chart_helpers.rs")),
            ("sample_data.rs", include_str!("sample_data.rs")),
            ("layout.rs", include_str!("layout.rs")),
            ("export/mod.rs", include_str!("export/mod.rs")),
            ("export/svg.rs", include_str!("export/svg.rs")),
            ("export/html.rs", include_str!("export/html.rs")),
            ("export/markdown.rs", include_str!("export/markdown.rs")),
            ("export/csv.rs", include_str!("export/csv.rs")),
            ("export/writer.rs", include_str!("export/writer.rs")),
            ("export/png.rs", include_str!("export/png.rs")),
        ];
        for (file, src) in sources {
            for (no, line) in src.lines().enumerate() {
                assert!(
                    !line.contains(DOT),
                    "middle dot separator in {file}:{}: {line}",
                    no + 1
                );
            }
        }
    }

    #[test]
    fn translation_table_has_unique_non_empty_entries() {
        let mut seen = HashSet::new();
        for (en, zh) in ZH_ENTRIES {
            assert!(seen.insert(*en), "duplicate translation key: {en}");
            assert!(!en.trim().is_empty() && !zh.trim().is_empty());
            let en_args = en.matches('{').count();
            let zh_args = zh.matches('{').count();
            assert_eq!(en_args, zh_args, "placeholder mismatch for '{en}'");
        }
    }

    #[test]
    fn translates_and_falls_back_to_source_key() {
        assert_eq!(tr(Lang::En, "Memory"), "Memory");
        assert_eq!(tr(Lang::Zh, "Memory"), "内存");
        assert_eq!(tr(Lang::Zh, "Not In Table 123"), "Not In Table 123");
        assert_eq!(
            trf(Lang::Zh, "Running {0}", &[&"CPU FP64"]),
            "正在运行 CPU FP64"
        );
        assert_eq!(trf(Lang::En, "Running {0}", &[&3]), "Running 3");
    }

    #[test]
    fn template_substitution_is_single_pass_and_preserves_unknown_placeholders() {
        // Repeated and out-of-order placeholders.
        assert_eq!(
            trf(Lang::En, "{1} then {0} then {1}", &[&"A", &"B"]),
            "B then A then B"
        );
        // Missing argument, leading-zero index, and unmatched braces stay literal.
        assert_eq!(trf(Lang::En, "Value {1}", &[&"A"]), "Value {1}");
        assert_eq!(trf(Lang::En, "Value {01}", &[&"A", &"B"]), "Value {01}");
        assert_eq!(trf(Lang::En, "Open { brace", &[&"A"]), "Open { brace");
        assert_eq!(trf(Lang::En, "Plain text", &[]), "Plain text");
        // Braces inside substituted arguments are not re-scanned as placeholders.
        assert_eq!(
            trf(Lang::En, "First {0} last {1}", &[&"{1}", &"done"]),
            "First {1} last done"
        );
        // Owned-argument variant matches the borrowed one.
        let args = vec!["CPU".to_string(), "10".to_string()];
        assert_eq!(
            trf_owned(Lang::En, "{0} stress test {1} min", &args),
            "CPU stress test 10 min"
        );
        assert_eq!(
            trf_owned(Lang::Zh, "{0} stress test {1} min", &args),
            trf(Lang::Zh, "{0} stress test {1} min", &[&"CPU", &"10"])
        );
    }

    #[test]
    fn formats_points_as_rounded_integers_in_both_languages() {
        assert_eq!(format_points(Lang::En, 1234.4), "1234 pts");
        assert_eq!(format_points(Lang::En, 1234.5), "1235 pts");
        assert_eq!(format_points(Lang::Zh, 1499.96), "1500 分");
        assert_eq!(format_points_number(-0.4), "0");
        assert_eq!(format_points_number(-2.5), "-3");
        assert_eq!(format_points_number(f64::NAN), "—");
        assert_eq!(format_points_number(f64::INFINITY), "—");
        assert_eq!(unit_label(Lang::Zh, "pts"), "分");
        assert_eq!(unit_label(Lang::Zh, "GB/s"), "GB/s");
        assert_eq!(localize_display_value(Lang::Zh, "1235 pts"), "1235 分");
        assert_eq!(localize_display_value(Lang::En, "1235 pts"), "1235 pts");
        assert_eq!(localize_display_value(Lang::Zh, "88.3 GB/s"), "88.3 GB/s");
    }

    #[test]
    fn localizes_domain_vocabularies_without_leaking_english() {
        let workload_ids = [
            "cpu.scalar_boost.v1",
            "cpu.fp64_gemm_mt.v1",
            "cpu.fp64_gemm_mt.v2",
            "cpu.fft_fp64_mt.v1",
            "cpu.thread_scaling.v1",
            "cpu.compression_mix.v1",
            "cpu.thermal_soak.v1",
            "mem.stream_triad.v1",
            "mem.pointer_chase_latency.v1",
            "mem.cache_latency_ladder.v1",
            "gpu.fp32_compute.v1",
            "gpu.fp16_gemm.v1",
            "gpu.vram_bandwidth.v1",
            "gpu.pcie_transfer.v1",
            "gpu.frame_pacing_sim.v1",
            "llm.decode_q4_cpu.v1",
            "llm.decode_q4_gpu.v1",
            "storage.seq1m_q8t1.v1",
            "storage.seq1m_q1t1.v1",
            "storage.rnd4k_q32t16.v1",
            "storage.rnd4k_q1t1.v1",
            "storage.mixed_70r30w_4k.v1",
            "stress.cpu_burn.v1",
            "stress.cpu_burn_std.v2",
            "stress.cpu_burn_max.v2",
            "stress.cpu_burn_thermal.v1",
            "stress.cpu_burn_hotspot.v1",
            "stress.gpu_burn.v1",
        ];
        for wid in workload_ids {
            let zh = workload_name(Lang::Zh, wid, "FALLBACK");
            assert_ne!(zh, "FALLBACK", "{wid} must be known");
            assert!(
                has_zh_translation(workload_name(Lang::En, wid, "")),
                "{wid}"
            );
        }
        for tier in caliper_core::StressIntensity::ALL {
            assert!(has_zh_translation(tier.label()), "tier {:?}", tier);
        }
        assert_eq!(
            workload_name(Lang::Zh, "custom.user_kernel.v3", "User Kernel"),
            "User Kernel"
        );
        assert_eq!(
            workload_name(Lang::Zh, "cpu.scalar_boost.v12", "x"),
            "CPU 单核睿频"
        );
        assert_eq!(
            workload_name(Lang::En, "cpu.scalar_boost", "x"),
            "CPU Single-Core Boost"
        );

        for sub in [
            Subsystem::Cpu,
            Subsystem::Memory,
            Subsystem::Gpu,
            Subsystem::Storage,
            Subsystem::System,
        ] {
            assert!(has_zh_translation(sub.display_name()));
        }
        for id in [
            ScenarioId::Gaming,
            ScenarioId::VideoRendering,
            ScenarioId::ScientificComputing,
            ScenarioId::DeepLearning,
            ScenarioId::OverclockTuning,
            ScenarioId::Custom,
        ] {
            assert!(has_zh_translation(scenario_title(Lang::En, id)));
            assert!(has_zh_translation(scenario_description(Lang::En, id)));
        }
        let fp = caliper_core::HardwareFingerprint::default();
        for (field, _) in caliper_core::hardware_fingerprint_entries(&fp) {
            assert!(has_zh_translation(field), "hardware field {field}");
        }
        for axis in [
            "CPU Single-Core",
            "CPU Multi-Core",
            "Memory Bandwidth",
            "Memory Latency",
            "GPU Compute",
            "Storage I/O",
        ] {
            assert!(has_zh_translation(axis), "radar axis {axis}");
        }
        assert_eq!(hardware_value(Lang::Zh, "unknown"), "未知");
        assert_eq!(
            hardware_value(Lang::Zh, "AMD Ryzen 9 9950X"),
            "AMD Ryzen 9 9950X"
        );
        assert_eq!(
            language_native_name(LanguagePreference::ZhCn, Lang::En),
            "简体中文"
        );
        assert_eq!(
            language_native_name(LanguagePreference::System, Lang::Zh),
            "跟随系统"
        );
    }
}
