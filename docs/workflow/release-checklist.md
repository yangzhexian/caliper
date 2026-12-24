# Caliper 发布前验收清单（Release Checklist）

本清单用于规范 **Caliper** 每次正式发布（如 `v0.1.0` 及后续版本）前的全链路质量核验，确保代码质量、基准测试科学性（`CV < 2%`、零算错）、桌面端低开销稳定性与 Windows 交付物完整性全部达标。

> 所有 PowerShell 命令均兼容 **Windows PowerShell 5.1** 与 **PowerShell 7+**。

---

## 阶段 1：版本号、变更与合规核对

- [ ] 核对根 [Cargo.toml](../../Cargo.toml) 中 `[workspace.package].version` 与目标发布版本（如 `0.1.0`）完全一致。
- [ ] 核对 [README.md](../../README.md) 特性清单、安装方式与命令行示例与当前代码一致。
- [ ] 核对 [docs/roadmap/development-plan.md](../roadmap/development-plan.md) 对应里程碑与 WP 勾选状态已同步更新。
- [ ] 核对许可与第三方声明文件齐全且无遗漏：
  - `LICENSE-MIT`、`LICENSE-APACHE`
  - `THIRD-PARTY-NOTICES.md`
  - `crates/caliper-telemetry/vendor/pawnio/COPYING`（PawnIO.Modules `LGPL-2.1-or-later`）
- [ ] 确认 `git status` 工作区干净，检查 `Cargo.lock` 无非预期新增外部依赖，且无未提交的临时文件。

---

## 阶段 2：CI 对等全量工程门禁（8/8）

执行与 `.github/workflows/ci.yml` 完整对齐的本地质量门禁：

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -CiParity
```

确认以下 8 项全部绿灯通过：
- [ ] Conventional Commits 校验（`scripts/check-commit-msg.ps1`）
- [ ] Rust 代码格式检查（`cargo fmt --all -- --check`）
- [ ] 视图逻辑零默认特性检查（`cargo check -p caliper-view-logic --no-default-features`）
- [ ] 全工作区 Clippy 零警告（`cargo clippy --workspace --all-targets -- -D warnings`）
- [ ] 全工作区单元与集成测试（`cargo test --workspace`）
- [ ] 生产源码零隐藏 Shell 子进程审计（`scripts/audit-subprocess.ps1`）
- [ ] `caliper-cli` 无头端到端 Smoke 测试（含 `scenarios` / `baselines` / `run --quick` / `list` / `compare` / `export`）
- [ ] `caliper-desktop` 编译验证（`--profile quick`）

---

## 阶段 3：基准测试方差与桌面稳定性回归门禁（`--release`）

在空闲 Windows 11 宿主机（关闭后台重负载、电源计划保持固定）执行 `--release` 自动化回归套件：

```powershell
# 1. 标准核心回归（8 项 CPU/Memory 核心负载 x 3 批次 + 桌面端探针）
powershell -ExecutionPolicy Bypass -File .\scripts\bench-regression.ps1 -Profile core

# 2. 可选：与上一版本归档基线对比防性能退化（退化 > 5% 自动拦截）
powershell -ExecutionPolicy Bypass -File .\scripts\bench-regression.ps1 -Profile core -Baseline .\target\regression-reports\baseline-v0.1.0.json

# 3. 可选：全子系统回归（额外覆盖 GPU 与 Storage Direct I/O 核心项）
powershell -ExecutionPolicy Bypass -File .\scripts\bench-regression.ps1 -Profile full
```

核验 `target/regression-reports/latest-core.md` 与 `latest-core.json` 全部达标：
- [ ] 总体判定 `Verdict: PASS`（退出码 `0`）。
- [ ] 8 项核心负载全部 `VerificationStatus::Passed`（零算错、零静默 `NotApplicable`）。
- [ ] 全部负载轮内最差变异系数 `Within CV < 2.00%`，跨批次中位数漂移 `Cross-Batch CV < 2.00%`。
- [ ] 若传入 `--baseline` 历史基线，所有负载相对变化率未触发退化拦截（`HigherIsBetter` 降幅 `<= 5%`、`LowerIsBetter` 增幅 `<= 5%`）。
- [ ] 桌面端稳定性探针全项通过：
  - `--smoke-compare` 退出码 `0`
  - 静止内存占用 `WorkingSet <= 80.0 MiB`
  - 静止 CPU 占用 `<= 0.50%`
  - 派生子进程数 `0`
  - `CloseMainWindow` 优雅退出码 `0`
- [ ] （可选）归档本次 `regression-core-*.json` 作为下一版本的防退化参照基线。

---

## 阶段 4：Windows 发行包构建与隔离复核

使用正式 `--release` 打包脚本生成便携 ZIP、NSIS 安装包及校验清单：

```powershell
# 本地若已安装 NSIS，可去掉 -ZipOnly 或加 -RequireInstaller 同时生成 setup.exe
powershell -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

在隔离临时目录完成以下复核：
- [ ] `dist/SHA256SUMS.txt` 与实际 `Caliper-<ver>-windows-x86_64-portable.zip`（及 `setup.exe`）的 `Get-FileHash -Algorithm SHA256` 逐字一致。
- [ ] `caliper-desktop.exe` PE 子系统为 `WINDOWS_GUI (2)`、`caliper-cli.exe` 为 `WINDOWS_CUI (3)`，且文件属性版本号与 `Cargo.toml` 一致。
- [ ] 解压便携 ZIP 至独立可写目录：
  - 确认包含 `caliper-desktop.exe`、`caliper-cli.exe`、`README.txt`、`LICENSE-MIT`、`LICENSE-APACHE`、`THIRD-PARTY-NOTICES.md`、`licenses/PawnIO-COPYING`。
  - 直接双击/启动 `caliper-desktop.exe` 零 UAC 弹窗、无控制台黑框闪现。
  - 执行 `.\caliper-cli.exe run --scenario overclock_tuning --label "portable-check" --quick`，确认批次自动写入 `<解压目录>\data\batches\`。
- [ ] （可选）在只读目录（或 `Program Files` 安装目录）启动验证数据目录自动回退至 `%LOCALAPPDATA%\dev.caliper.bench`。
- [ ] 清理本地测试生成的临时目录与 `dist/` 临时产物（不提交二进制至仓库）。

---

## 阶段 5：Tag 推送与 GitHub Release 验收

确认本地 `main` 分支与远端同步且上述 4 个阶段全部通过后，推送版本标签触发 [.github/workflows/release.yml](../../.github/workflows/release.yml)：

```powershell
git tag -a v0.1.0 -m "Release Caliper v0.1.0"
git push origin v0.1.0
```

流水线完成后在 GitHub Releases 页面逐项确认：
- [ ] `Release` Workflow 中 `release-windows` Job 绿灯完成（含版本与 Tag 一致性校验、完整验证门禁、NSIS 打包与便携 ZIP 隔离 Smoke 测试）。
- [ ] Release Assets 完整包含 3 个文件：
  - `Caliper-<ver>-windows-x86_64-portable.zip`
  - `Caliper-<ver>-windows-x86_64-setup.exe`
  - `SHA256SUMS.txt`
- [ ] 从 GitHub Release 实际下载压缩包与 `SHA256SUMS.txt`，本地复算 SHA-256 一致并成功启动验证。
- [ ] 补充或审校 Release Notes（核心特性亮点、已知限制与可选 PawnIO 安装说明）。
