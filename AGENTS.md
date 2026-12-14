# AGENTS.md — Caliper AI 协作开发指南

本文件为所有进入本仓库的 AI 编程助手（Antigravity、Claude Code、Codex、Copilot 等）提供最高优先级的工程上下文与硬性约定。

---

## 1. 项目定位

**Caliper** 是一款简约、现代、高性能的 Windows 硬件基准测试与调优多批次对比工具，采用 **Rust + GPUI Kit** 构建（架构参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)）。
- 覆盖硬件：CPU、内存/缓存、GPU、硬盘。
- 覆盖场景：游戏、视频渲染、科学计算、深度学习、超频与散热调优。
- 核心价值：以「批次（Batch）」为单位固化硬件环境指纹与遥测，通过直观图表对比多次调优（BIOS / EXPO / PBO 负压 / 硅脂散热等）的真实性能、能效比（Perf/Watt）与稳定性。

---

## 2. 权威文档索引（开工前按需必读）

- 行业调研与基准设计原则：[docs/research/benchmark-methodology.md](docs/research/benchmark-methodology.md)
- 系统架构与模块边界：[docs/architecture/overview.md](docs/architecture/overview.md)
- 持久化数据模型（Schema v1）：[docs/architecture/data-schema.md](docs/architecture/data-schema.md)
- 分阶段开发计划与 WP 清单：[docs/roadmap/development-plan.md](docs/roadmap/development-plan.md)
- AI 辅助迭代标准工作流：[docs/workflow/ai-dev-workflow.md](docs/workflow/ai-dev-workflow.md)
- Conventional Commits 规则：[docs/workflow/conventional-commits.md](docs/workflow/conventional-commits.md)

---

## 3. 架构红线（不可违反）

1. **严守单向无环分层**：
   - `caliper-core` 不得依赖任何 UI、Windows 图形 API 或具体传感器采集库。
   - `caliper-view-logic` 不得依赖 `gpui` / `gpui-kit`；所有图表投影、归一化、Delta 计算必须保留在 `view-logic` 中并有快速单元测试覆盖。
   - `caliper-telemetry` 遇到缺失传感器或无权限时必须返回 `None` / 警告，绝不允许 panic。
2. **基准测试科学性红线**：
   - 所有性能计算核必须用 `std::hint::black_box` 防死代码消除，并附带结果校验或不可消除依赖。
   - 严禁在不升级 `workload_id`（如 `.v2`）的情况下修改已有基准核的算力口径，避免历史批次对比失真。
   - 内存带宽测试数组规模必须显著超过系统 LLC（默认 ≥ 4×LLC），磁盘测试必须使用 Windows Direct I/O 绕过页缓存。
3. **数据向后兼容**：
   - `schema_version = 1` 内只允许新增带 `#[serde(default)]` 的字段，禁止静默删除或重命名已落盘字段。
4. **Windows 环境兼容**：
   - 优先考虑 Windows 11 x86_64 MSVC 工具链；脚本须同时兼容 Windows PowerShell 5.1（勿在 PS 5.1 中使用 `&&`）。

---

## 4. 常用开发与验证命令

```powershell
# 1. 初始化本地 Conventional Commits Git Hook（首次克隆后执行）
powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1

# 2. 标准全量验证门禁（每次提交前必跑：fmt + clippy + test）
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1

# 3. 仅测试核心纯 Rust 逻辑（无 GPUI 编译开销，秒级完成）
cargo test -p caliper-core -p caliper-workloads -p caliper-telemetry -p caliper-view-logic -p caliper-cli

# 4. 运行无头 CLI 列出场景 / 执行快速测试 / 多批次对比
cargo run --release -p caliper-cli -- scenarios
cargo run --release -p caliper-cli -- run --scenario overclock_tuning --label "baseline" --quick
cargo run --release -p caliper-cli -- list
cargo run --release -p caliper-cli -- compare --all

# 5. 构建与启动原生 GPUI Kit 桌面应用（quick profile 加速增量构建）
cargo run --profile quick -p caliper-desktop
```

---

## 5. Git 提交硬性要求

- **100% 遵守 Conventional Commits 1.0.0**：`<type>(<scope>): <description>`。
- 标准 `type`：`feat | fix | perf | refactor | docs | test | build | ci | chore | style | revert`。
- 标准 `scope`：`core | workloads | telemetry | view-logic | cli | desktop | workspace | workflow | research | architecture | roadmap`。
- 禁止使用 `--no-verify` 绕过 `.githooks/commit-msg` 校验。
- 每完成一个 Work Package 后，须同步勾选 `docs/roadmap/development-plan.md` 中的对应条目。
