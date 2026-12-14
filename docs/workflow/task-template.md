# AI 迭代任务单模板（Work Package Task Template）

复制以下模板发给 AI 助手，即可启动一次高确定性的迭代开发会话。

```markdown
## 任务目标
- **Work Package ID**: WP-XXX
- **目标摘要**: （一句话描述本次要交付什么能力）
- **所属阶段**: M1 / M2 / M3 / M4 / M5 / M6

## 背景与约束
- 先阅读 `AGENTS.md`、`docs/roadmap/development-plan.md` 及相关架构文档。
- 严格遵守单向 Crate 依赖层级，不破坏 `schema_version = 1` 兼容性。
- 若改动涉及基准算法得分口径变化，须升级 `workload_id` 版本后缀。

## 具体需求
1. ...
2. ...
3. ...

## 验收标准（Acceptance Criteria）
- [ ] 核心逻辑附带可复现单元测试（覆盖正常路径与边界条件）
- [ ] `scripts/verify.ps1` 全部通过（fmt + clippy -D warnings + test）
- [ ] 通过 CLI 或桌面端端到端实测验证并记录关键输出
- [ ] 更新 `docs/roadmap/development-plan.md` 对应勾选状态
- [ ] 按 Conventional Commits 规范完成原子 Git 提交

## 会话结束交接输出（请 AI 在回复末尾提供）
- 完成的 Commit 列表（hash + message）
- 新增/修改的关键文件清单
- 验证命令与实测结果摘要
- 遗留问题或下一个推荐的 WP-XXX
```
