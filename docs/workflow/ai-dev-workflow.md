# AI 辅助持续迭代开发标准工作流（SOP）

本规范专为 **人类开发者 + AI 编程助手（Antigravity / Claude Code / Codex / Copilot）** 长期协同迭代 **Caliper** 而设计，目标是让每一次迭代做到 **上下文零丢失、架构不腐化、测试可验证、提交历史干净可追溯**。

---

## 1. 标准迭代闭环（6 步法）

每次开启新的开发任务（对应 Roadmap 中的一个 Work Package，如 `WP-101`）严格执行以下 6 步：

```mermaid
flowchart LR
    S1["1. 上下文加载<br/>读 AGENTS.md + Roadmap"] --> S2["2. 任务规格对齐<br/>拆解验收标准与影响边界"]
    S2 --> S3["3. 分支与最小改动<br/>严守分层架构与红绿 TDD"]
    S3 --> S4["4. 自动化门禁验证<br/>运行 scripts/verify.ps1"]
    S4 --> S5["5. 规范化提交<br/>Conventional Commits + Hook"]
    S5 --> S6["6. 状态回写与交接<br/>更新 Roadmap 勾选与决策记录"]
```

### Step 1：会话上下文加载（Context Bootstrap）
AI 在动手写代码之前，**必须**按以下顺序读取最少但充分的权威文档：
1. 根目录 [AGENTS.md](../../AGENTS.md)（架构红线、常用命令、禁止事项）
2. [development-plan.md](../roadmap/development-plan.md)（确认当前 Milestone 与要认领的 `WP-xxx`）
3. 涉及模块的对应设计文档（如改动存储看 `data-schema.md`，改动测试核看 `benchmark-methodology.md`）
4. `git log -n 10 --oneline` 与 `git status`（了解最近迭代进度与工作区状态）

### Step 2：任务规格与范围锁定（Spec-First）
- **单次会话只聚焦 1 个 Work Package**（或 1 个明确缺陷），避免跨 4 个 crate 顺手大重构。
- 在编码前先用 5–10 行明确：
  - 修改哪些 crate / 文件；
  - 公开 trait / 数据结构变更（遵循 `data-schema.md` 的向后兼容约束）；
  - 可自动执行的验证命令与通过条件。

### Step 3：分层开发与红绿 TDD
- **优先在无 UI crate 中完成逻辑与单测**：
  - 统计与模型变更 → `caliper-core`
  - 基准内核与校验 → `caliper-workloads`
  - 图表投影与格式化 → `caliper-view-logic`
  - 硬件采集与外部日志解析 → `caliper-telemetry`
- **最后再接入 `caliper-cli` 或 `caliper-desktop`**。这样可以保证 90% 的开发迭代在秒级单测闭环内完成，无需每次重编 GPUI。
- **基准内核改动铁律**：
  - 必须使用 `std::hint::black_box` 防止编译器消除；
  - 凡改变同硬件得分口径的内核重构，必须升级 `workload_id` 后缀（`.v2`）；
  - 数学/内存类内核必须附带确定性结果自校验（Checksum / Residual）。

### Step 4：统一本地验证门禁（Verification Gate）
提交前**必须**执行仓库内置的一键门禁脚本：

```powershell
pwsh -NoProfile -File .\scripts\verify.ps1
# 或在 Windows PowerShell 5.1 中：
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1
```

门禁包含 4 道关卡，**全部退出码为 0 才允许提交**：
1. `cargo fmt --all -- --check`（格式 100% 统一）
2. `cargo clippy --workspace --all-targets -- -D warnings`（零警告）
3. `cargo test --workspace`（全部单元与集成测试通过）
4. 若修改了 `caliper-cli` 或 `caliper-workloads`，执行一次快速冒烟运行（`caliper-cli run --scenario overclock_tuning --iterations 1 --quick`）确认端到端可用。

### Step 5：Conventional Commits 原子提交
- 每次提交只做一件语义完整的事（例如先把 `feat(workloads): ...` 提交，再把 `docs(roadmap): ...` 或 `feat(desktop): ...` 单独提交）。
- 仓库已配置 `.githooks/commit-msg` 自动拦截不符合 [Conventional Commits](./conventional-commits.md) 规则的提交信息。

### Step 6：进度回写与上下文交接（Session Handoff）
任务完成后必须做两件事：
1. 在 `docs/roadmap/development-plan.md` 中将已完成的 `WP-xxx` 勾选为 `[x]`；
2. 若引入了重要架构决策或踩坑记录，补充到 `docs/architecture/` 对应章节，确保下一次 AI 会话无需重复踩坑。

---

## 2. 给 AI 派发迭代任务的标准提示词范式

向 AI 发起一次新迭代时，可直接套用以下简洁模板（完整版见 [task-template.md](./task-template.md)）：

```text
请先阅读 E:\10-CPU_overclock\caliper\AGENTS.md 和 docs/roadmap/development-plan.md。
本次任务：实现 WP-101（CPU 阶梯线程扩展测试）。
要求：
1. 先给出修改方案与测试计划；
2. 严守 crate 分层，不破坏 Schema v1 兼容；
3. 完成后运行 scripts/verify.ps1 确保全绿；
4. 按 Conventional Commits 规范提交并更新 development-plan.md 勾选状态。
```

---

## 3. 多 Agent 并行开发边界建议

当使用多子代理（Subagents / Parallel Tasks）并行推进多个 WP 时，按以下文件所有权切分可做到**零合并冲突**：

| 并行通道 | 独占目录 | 典型任务 |
| :--- | :--- | :--- |
| **引擎通道 A** | `crates/caliper-workloads/src/cpu*`, `mem*` | CPU/内存新基准核开发与单测 |
| **引擎通道 B** | `crates/caliper-workloads/src/storage*`, `gpu*` | Direct I/O 与 `wgpu` 计算核开发 |
| **遥测通道 C** | `crates/caliper-telemetry/` | Windows 传感器采集、Argus/HWiNFO 导入 |
| **视图通道 D** | `crates/caliper-view-logic/` + `apps/caliper-desktop/` | 图表数据投影与 GPUI Kit 页面开发 |

> 公共契约文件（`crates/caliper-core/src/model.rs`）应由协调者先落地提交，再派发下游并行开发。
