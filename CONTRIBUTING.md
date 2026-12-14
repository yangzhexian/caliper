# 贡献与协作指南（Contributing）

感谢参与 **Caliper** 开发！无论是人工提交还是 AI 辅助迭代，请遵守以下基本规范：

1. **先配置本地 Git Hook**：
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1
   ```
2. **遵循 Conventional Commits 1.0.0**：详细规则见 [docs/workflow/conventional-commits.md](docs/workflow/conventional-commits.md)。
3. **遵循架构边界与 AI 迭代 SOP**：见 [AGENTS.md](AGENTS.md) 与 [docs/workflow/ai-dev-workflow.md](docs/workflow/ai-dev-workflow.md)。
4. **提交前必须通过门禁脚本**：
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1
   ```
5. **保持单次提交原子性**：一个 Commit 只表达一个清晰变更；功能代码与非关联文档重构请分开提交。
