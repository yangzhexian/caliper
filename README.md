# Caliper

**简约、现代、高性能的 Windows 全硬件基准测试与多批次调优对比工具**（基于 **Rust + GPUI Kit** 构建，架构参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)）。

Caliper 专为 CPU 超频 / PBO 负压、内存 EXPO 与小参优化、散热改造（换硅脂 / 相变片 / 水冷调校）及整机升级前后对比而打造：将 **CPU、内存/缓存、GPU、硬盘** 的场景化基准测试、硬件环境指纹与多批次可视化图表对比融为一体。

---

## 核心特性规划

- **全硬件一体化内核**：覆盖 CPU（单/多核、线程扩展、AVX/FP64 科学计算与确定性防静默算错校验）、内存与缓存（STREAM 持续带宽、L1→DRAM 指针追逐延迟）、GPU（`wgpu` DX12/Vulkan 计算、显存与 PCIe 带宽、帧时间 1% Low）、存储（Windows Direct I/O 绕过缓存读写与 P99 延迟）。
- **五大场景化套装**：
  - `gaming` — 游戏性能（单/少核响应、缓存/内存延迟、着色器与 1% Low、随机 4K 加载）
  - `video_rendering` — 视频渲染与内容创作（全核稳态吞吐、大文件顺序读写、内存带宽）
  - `scientific_computing` — 科学计算与仿真（FP64 矩阵计算 + 残差校验、多线程扩展曲线、大内存带宽）
  - `deep_learning` — 深度学习与本地 AI（FP16/FP32 GEMM、显存/PCIe 带宽、模拟 LLM Decode `tok/s`）
  - `overclock_tuning` — 超频与散热调优对比（峰值 vs 稳态、能效比 Perf/Watt、时钟拉伸与温度对比）
- **原生多批次图表对比**：按「批次（Batch）」固化 BIOS、内存频率、电源计划与调优标签，提供分组柱状图、扩展折线图、多维雷达图与能效散点图对比。
- **双入口设计**：原生 120 FPS **GPUI Kit** 桌面应用 + 高效无头 CLI（`caliper-cli`），方便脚本批跑与 AI 持续自动化验证。

---

## 快速开始

### 环境要求
- Windows 11 (x86_64) + Visual Studio 2022 MSVC 工具链
- Rust Stable (`1.95+`，edition 2024)

### 初始化 Git Hook（启用 Conventional Commits 自动校验）
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1
```

### 运行测试与门禁验证
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1
```

### CLI 快速体验（无需编译完整 GUI 即可秒跑）
```powershell
# 查看内置五大测试场景
cargo run --release -p caliper-cli -- scenarios

# 执行一次快速调优基准测试并打标签
cargo run --release -p caliper-cli -- run --scenario overclock_tuning --label "BIOS 1402 / 4800 Stock" --quick

# 查看历史批次并输出多批次对比表
cargo run --release -p caliper-cli -- list
cargo run --release -p caliper-cli -- compare --all
```

### 启动原生 GPUI Kit 桌面壳
```powershell
cargo run --profile quick -p caliper-desktop
```

---

## 文档导航

| 文档 | 内容说明 |
| :--- | :--- |
| [AGENTS.md](AGENTS.md) | AI 编程助手统一入口与架构红线 |
| [基准方法论深度调研](docs/research/benchmark-methodology.md) | 12+ 行业主流跑分平台机制调研与 Caliper 测试铁律 |
| [系统架构设计](docs/architecture/overview.md) | Crate 分层依赖图、执行管线与 UI 规范 |
| [数据模型规范（Schema v1）](docs/architecture/data-schema.md) | 批次存储格式、硬件指纹与版本兼容性约束 |
| [分阶段迭代开发计划](docs/roadmap/development-plan.md) | M0–M6 里程碑与全部 Work Package 清单 |
| [AI 辅助开发标准工作流](docs/workflow/ai-dev-workflow.md) | 6 步迭代闭环、验证门禁与多 Agent 协作边界 |
| [Conventional Commits 规范](docs/workflow/conventional-commits.md) | 提交格式、Scope 枚举与本地钩子校验 |
