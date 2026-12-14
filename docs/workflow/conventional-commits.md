# Conventional Commits 1.0.0 提交规范

本项目严格遵循 [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/)，并通过仓库内 `.githooks/commit-msg` 自动校验，确保人工与 AI 的每一次提交都可直接用于变更日志生成与语义化版本（SemVer）演进。

---

## 1. 提交信息格式

```text
<type>(<scope>)[!]: <description>

[optional body]

[optional footer(s)]
```

### 强制规则
1. **`<type>` 必填**，必须来自下方允许列表。
2. **`(<scope>)` 强烈建议填写**，须为小写字母/数字/连字符，且优先从下方标准 Scope 列表选取。
3. **`<description>` 必填**：
   - 使用祈使句现在时（英文优先，如 `add`、`fix`、`implement`，或清晰简洁的中文动宾短语）；
   - 首行总长度建议 **≤ 72 字符**（硬限制 ≤ 100 字符）；
   - 末尾**不要**加句号 `.`。
4. **破坏性变更（Breaking Change）**：在 `<type>` 或 `(<scope>)` 后加 `!`，并在 footer 中补充 `BREAKING CHANGE: <说明>`。

---

## 2. 允许的 `<type>` 列表

| Type | 用途 | 是否触发 SemVer 变更 |
| :--- | :--- | :---: |
| `feat` | 新增用户可见功能、基准测试项、图表视图、CLI 子命令 | `MINOR` |
| `fix` | 修复 Bug、计算错误、崩溃、UI 显示异常 | `PATCH` |
| `perf` | 性能优化（不改变对外语义，如降低遥测开销或优化图表渲染） | `PATCH` |
| `refactor` | 代码重构（既非新增功能也非修 Bug） | — |
| `docs` | 仅文档更新（调研报告、架构设计、Roadmap、README、注释） | — |
| `test` | 新增或修正单元测试 / 集成测试 | — |
| `build` | 构建系统、Cargo 依赖、`Cargo.toml` Profile、打包脚本变更 | — |
| `ci` | CI/CD 流水线、GitHub Actions、验证脚本变更 | — |
| `chore` | 杂项维护（`.gitignore`、Git Hooks、格式化配置、版本杂务） | — |
| `style` | 纯代码格式调整（`cargo fmt` 等，不影响逻辑） | — |
| `revert` | 回滚某次历史提交（格式：`revert: <原提交首行>`） | — |

---

## 3. Caliper 标准 `<scope>` 列表

| Scope | 对应范围 |
| :--- | :--- |
| `core` | `crates/caliper-core`（模型、场景、统计引擎、存储） |
| `workloads` | `crates/caliper-workloads`（CPU/内存/GPU/存储基准核） |
| `telemetry` | `crates/caliper-telemetry`（硬件指纹、传感器、Argus/HWiNFO 导入） |
| `view-logic` | `crates/caliper-view-logic`（图表数据投影与对比视图逻辑） |
| `cli` | `crates/caliper-cli`（命令行入口） |
| `desktop` | `apps/caliper-desktop`（GPUI Kit 桌面端 UI） |
| `workspace` | 根目录 `Cargo.toml` 与全局工具链配置 |
| `workflow` | `AGENTS.md`、`docs/workflow/`、`scripts/`、`.githooks/` |
| `research` | `docs/research/` 调研文档 |
| `architecture` | `docs/architecture/` 架构与 Schema 文档 |
| `roadmap` | `docs/roadmap/` 开发计划 |

---

## 4. 正确与错误示例

**✅ 正确示例：**
```text
feat(workloads): add multi-level cache pointer-chasing latency benchmark
fix(core): handle zero baseline variance in significance test
perf(desktop): throttle chart redraws during active benchmark runs
docs(research): document industry benchmark methodologies and Argus patterns
chore(workflow): configure conventional commits git hook and verify script
feat(core)!: upgrade batch manifest storage to schema v2

BREAKING CHANGE: batch JSON files now require schema_version = 2 with explicit migration.
```

**❌ 错误示例（将被 `.githooks/commit-msg` 自动拒绝）：**
```text
update code                           # 缺少 type 与冒号
Feat(core): add something.            # type 大写且末尾有句号
fix:                                  # 缺少 description
WIP temp commit                       # 非法 type
```

---

## 5. 本地启用自动校验

在仓库根目录执行一次即可启用本仓库的 Git Hook 与提交模板：

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1
```
