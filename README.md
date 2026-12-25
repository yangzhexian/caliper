<p align="center">
  <img src="apps/caliper-desktop/assets/caliper.svg" alt="Caliper logo" width="128" height="128" />
</p>

<h1 align="center">Caliper</h1>

<p align="center">
  <strong>Native Windows hardware benchmarking, sustained stress testing, and multi-batch tuning comparison.</strong><br />
  Built with Rust + GPUI Kit.
</p>

<p align="center">
  <a href="https://github.com/yangzhexian/caliper/releases"><img alt="GitHub release" src="https://img.shields.io/github/v/release/yangzhexian/caliper?style=flat-square&label=release" /></a>
  <a href="https://github.com/yangzhexian/caliper/commits/main"><img alt="Last commit" src="https://img.shields.io/github/last-commit/yangzhexian/caliper?style=flat-square" /></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x86__64-0078D4?style=flat-square&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-1.95%2B%20%C2%B7%20edition%202024-000000?style=flat-square&logo=rust&logoColor=white" />
  <a href="#license"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square" /></a>
</p>

> Tuning a machine one BIOS setting at a time? Caliper turns every tweak into a comparable **batch** — hardware fingerprint, raw scores, thermals, power, and stability — then shows you what actually got faster.

Caliper is built for the people who chase the last few percent: PBO curve-optimizer offsets, EXPO timings and DDR5 sub-timings, GPU undervolts, thermal-paste and PTM7950 swaps, fan curves, and before/after upgrade comparisons. It combines **20 native benchmarks across CPU, memory, GPU, and storage**, **4 sustained stress tiers**, **500 ms native telemetry**, and **multi-batch visual comparison** in a single lightweight native app.

<p align="center">
  <sub>Windows 10 / 11 (x86_64) · no runtime, no browser engine, no background service</sub>
</p>

---

## Beyond a one-shot score

- **Built for A/B/C, not B/A.** Every run is persisted as a self-contained batch with its hardware fingerprint and telemetry stream. Select 2–6 batches, pick any baseline, and compare them side by side.
- **Perf-per-Watt is a first-class metric.** Power, temperature, effective clock, and clock-stretching signals are recorded alongside every score, so efficiency gains and silent throttling are visible instead of hidden.
- **Silent miscalculation is caught, not averaged away.** Compute kernels use `std::hint::black_box` plus deterministic checksums and residual validation — an unstable PBO negative offset or overclock that corrupts results shows up as a failed check instead of a suspiciously high score.
- **Zero subprocess hardware probing.** SMBIOS, registry, DXGI, SetupAPI, and `powrprof` are read in-process — no hidden `powershell` or `cmd.exe` children, no UAC prompt at launch, no antivirus false positives.
- **One report, every audience.** Export Markdown for forums and Obsidian, UTF-8 BOM CSV for Excel, a self-contained offline HTML report, pure-vector SVG charts, 2× PNG charts in English or Chinese, or a complete bundle.
- **Scriptable end to end.** The same engine runs behind the desktop app and the headless `caliper-cli`, including a repeatable regression and variance gate for release validation.

---

## Features

### Benchmarks

20 active workloads across four subsystems, every one anchored to the public, versioned reference baseline **`caliper-ref-2026-v1` (`1000 pts`)**. Verify the reference numbers at any time with `caliper-cli baselines --all`.

| Subsystem | Workloads |
| :--- | :--- |
| **CPU (6)** | Single-core scalar boost (`cpu.scalar_boost.v1`) · runtime-dispatched AVX2 / AVX-512 FP64 tiled DGEMM (`cpu.fp64_gemm_mt.v2`) · 64K-point complex FP64 FFT/IFFT (`cpu.fft_fp64_mt.v1`) · `1 → LogicalMax` thread-scaling sweep (`cpu.thread_scaling.v1`) · multi-threaded LZ4 compression + integer hash mix (`cpu.compression_mix.v1`) · thermally steady sustained throughput (`cpu.thermal_soak.v1`) |
| **Memory & cache (3)** | LLC-exceeding STREAM Triad bandwidth (`mem.stream_triad.v1`) · `16 KiB → 256 MiB` Sattolo-ring L1/L2/L3/DRAM pointer-chase latency ladder (`mem.cache_latency_ladder.v1`) · CPU 8B Q4_0 LLM decode equivalent (`llm.decode_q4_cpu.v1`, tok/s) |
| **GPU (6)** | Cross-vendor `wgpu` compute over DX12 / Vulkan: FP32 shader compute (`gpu.fp32_compute.v1`) · shared-memory tiled FP16 GEMM (`gpu.fp16_gemm.v1`) · large-buffer VRAM STREAM Triad bandwidth (`gpu.vram_bandwidth.v1`) · PCIe host ↔ device bidirectional transfer (`gpu.pcie_transfer.v1`) · 1080p multi-frame pacing with Avg FPS / 1% Low / P99 (`gpu.frame_pacing_sim.v1`) · GPU 8B Q4_0 LLM decode (`llm.decode_q4_gpu.v1`, tok/s) |
| **Storage (5)** | Windows Direct I/O (`FILE_FLAG_NO_BUFFERING \| FILE_FLAG_WRITE_THROUGH`), bypassing the page cache: `Seq1M Q8T1`, `Seq1M Q1T1`, `Rnd4K Q32T16`, `Rnd4K Q1T1`, and `70R/30W Mixed 4K` — reporting MB/s, IOPS, and P99 latency (µs), and cleaning up temporary test files automatically |

- All compute kernels guard against dead-code elimination and validate results; any mismatch is recorded as a per-workload verification failure.
- Memory bandwidth arrays are sized well beyond the system LLC (≥ 4× LLC by default), and storage tests never measure the page cache.
- Changing a kernel's scoring semantics requires bumping its `workload_id` (e.g. `.v2`), so historical batches stay comparable.

### Scenarios and custom presets

Five weighted-geometric-mean scenarios ship built in:

| Scenario | Focus |
| :--- | :--- |
| `gaming` | Gaming responsiveness and frame pacing |
| `video_rendering` | Rendering and content creation |
| `scientific_computing` | Scientific compute and parallel simulation |
| `deep_learning` | Local AI and inference throughput |
| `overclock_tuning` | Overclock and cooling comparison across all subsystems |

Create, clone, edit, and delete your own presets from the desktop app or the CLI. Presets are stored in `<data_dir>/presets/custom-scenarios.json` with per-workload weights, iterations, cooldown, and soak duration.

### Sustained stress testing

Run **CPU-only**, **GPU-only**, or **CPU + GPU dual** stress with four CPU intensity tiers:

- **`standard`** — balanced multi-threaded FP and memory pressure for cooler, paste, and fan-curve comparisons.
- **`max`** — dense AVX2 / AVX-512 matrix burn to saturate PPT limits and validate overclock stability.
- **`thermal`** — high-PPT L1 rotation reproducing ~200 W / 95 °C all-core cooling capacity.
- **`hotspot`** — concentrated single-CCD heat flux for 95 °C hotspot and thermal-interface testing.

Runs default to 10 minutes (5, 20, or custom durations available). Burn threads run at `THREAD_PRIORITY_IDLE`, so the UI stays responsive at full load while every computation is self-checked. Caliper automatically computes **final-1/3 steady-state temperature, power, and effective clock**, plus a thermal-throttle index and CCD temperature delta.

### Native hardware fingerprint and live telemetry

- **Hardware fingerprint** — 13 environment fields (CPU model and topology, BIOS, memory speed and capacity, GPU, storage, power plan, and more) captured in-process in milliseconds.
- **500 ms live telemetry** — real Windows PDH/PCW busy percentage and effective clock (including clock-stretching detection), NVIDIA **NVML**, AMD **ADL** / DXGI, plus optional MSR/SMN package temperature and power via the officially Microsoft-signed [PawnIO](https://pawnio.eu/) driver and embedded signed modules when installed by the user.
- **Telemetry import** — one-click import and time-window correlation of **Argus `.hist`** (ARGH v3) and **HWiNFO `.csv`** sensor logs.
- **Graceful degradation** — missing sensors or denied permissions return `None` with a warning; nothing panics.

### Desktop UI and comparison workbench

- Native **GPUI Kit** shell with instant English / Simplified Chinese switching and dark, light, or follow-system themes.
- Argus-style smooth scrolling live dashboard, isolated so 60 Hz chart animation never repaints the surrounding shell.
- Compare view with six modes: compact value matrix, trend, thermals timeline, multi-batch curves, six-axis capability radar, and Perf-per-Watt efficiency scatter.
- Batch library with search, scenario/tag filters, inline editing, and a Hardware Diff drawer that highlights exactly which hardware fields changed between baseline and target.
- Export to **Markdown**, **UTF-8 BOM CSV**, **offline single-file HTML**, **four SVG chart families**, **bilingual 2× PNG**, or a complete **bundle**.

### Headless CLI and regression harness

Everything the desktop app can run, `caliper-cli` can run headless — for scripting, fleet testing, CI, and AI-assisted iteration. `verify-regression` combines variance gates (within-run CV, cross-batch drift), a historical baseline comparison, and optional desktop memory/CPU/zero-child-process probes into a Schema v1 JSON + Markdown report.

---

## Platform support

| Capability | Windows 10 / 11 x86_64 | Notes |
| :--- | :---: | :--- |
| Desktop app (GPUI Kit) | ✅ | Native window, dark/light themes, EN / 中文 |
| CPU, memory, GPU, storage benchmarks | ✅ | GPU compute requires a DX12 or Vulkan capable adapter |
| CPU / GPU / dual stress tests | ✅ | Four CPU intensity tiers |
| Live telemetry | ✅ | PDH/PCW, NVML, ADL, DXGI |
| Package temperature and power via MSR/SMN | ⚠️ | Requires optional elevated mode and the official PawnIO driver |
| Argus `.hist` / HWiNFO `.csv` import | ✅ | Automatic time-window correlation |
| Portable ZIP / NSIS installer | ✅ | Installer requires NSIS 3.x to build from source |
| Linux / macOS | — | Not supported |

> Feature availability depends on what the hardware and sensor backends actually report. Caliper never fabricates missing readings.

---

## Install

> [!IMPORTANT]
> Close other hardware monitors and benchmark tools before running benchmarks. They compete for sensors and can skew power, temperature, and frame-pacing results.

Download the latest **Windows x86_64** package from [GitHub Releases](https://github.com/yangzhexian/caliper/releases):

| Package | File | Use when | Default data directory |
| :--- | :--- | :--- | :--- |
| **Portable ZIP** | `Caliper-<version>-windows-x86_64-portable.zip` | No install, run from a USB stick, or keep data beside the app | `<extracted_dir>\data` |
| **Standard installer** | `Caliper-<version>-windows-x86_64-setup.exe` | Bilingual wizard, per-user install without admin rights, Start Menu / desktop shortcuts, optional `PATH` entry | `<install_dir>\data` (falls back to `%LOCALAPPDATA%\dev.caliper.bench` if the install directory is read-only) |
| **Checksums** | `SHA256SUMS.txt` | Verify downloaded artifacts | — |

### Good to know

- **No forced elevation.** Both the installer and the app manifest run per-user / `asInvoker`; double-click and go. Elevation is opt-in from **Settings** only when MSR hardware sensors are needed.
- **Uninstall keeps your data by default.** Historical batches, custom presets, and configuration are preserved unless you explicitly opt into removal in the NSIS uninstaller.
- **Data directory precedence.** `--data-dir` argument > `CALIPER_DATA_DIR` environment variable > `<exe_dir>\data` (if writable) > `%LOCALAPPDATA%\dev.caliper.bench`.

Verify a download with PowerShell:

```powershell
Get-FileHash .\Caliper-0.1.0-windows-x86_64-portable.zip -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

---

## Build from source

### Requirements

- Windows 10 / 11 (x86_64)
- Visual Studio 2022 MSVC build tools and the Windows 10/11 SDK (providing `rc.exe`)
- Rust stable (**1.95.0+**, edition 2024)
- Optional: [NSIS 3.x](https://nsis.sourceforge.io/) (`winget install NSIS.NSIS`) for building the `.exe` installer; without it the packaging script still produces the portable ZIP

> Scripts are written for Windows PowerShell 5.1 as well as PowerShell 7+. Do not use `&&` in PowerShell 5.1.

### First-time setup and the verification gate

```powershell
# Install the local Conventional Commits commit hook
powershell -ExecutionPolicy Bypass -File .\scripts\setup-hooks.ps1

# Run the full gate equivalent to GitHub Actions CI
# (fmt + --no-default-features check + clippy -D warnings + test + subprocess audit + CLI smoke + desktop build)
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -CiParity
```

Fast pure-Rust test loop without GPUI compile overhead:

```powershell
cargo test -p caliper-core -p caliper-workloads -p caliper-telemetry -p caliper-view-logic -p caliper-cli
```

### Run and package

```powershell
# Build and launch the native GPUI Kit desktop app (quick profile = faster incremental builds)
cargo run --profile quick -p caliper-desktop

# Produce the portable ZIP, NSIS installer (when makensis is found), and SHA256SUMS.txt in dist/
powershell -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

To exercise the full desktop comparison path automatically (used by the regression runner):

```powershell
cargo run --profile quick -p caliper-desktop -- --smoke-compare
```

---

## Usage (CLI)

```powershell
# Inspect scenarios and the public reference baseline (caliper-ref-2026-v1)
cargo run --release -p caliper-cli -- scenarios
cargo run --release -p caliper-cli -- baselines --all

# Run a quick or full tuning benchmark and tag the batch
cargo run --release -p caliper-cli -- run --scenario overclock_tuning --label "BIOS 1402 / EXPO 6000" --quick

# Sustained stress test (CPU four tiers / GPU / dual)
cargo run --release -p caliper-cli -- stress --target cpu --intensity thermal --minutes 10 --label "PTM7950 10m"

# Manage custom presets
cargo run --release -p caliper-cli -- presets list
cargo run --release -p caliper-cli -- presets create --name "Daily driver" --from-scenario gaming --iterations 3

# Compare batches, export reports, and import external sensor logs
cargo run --release -p caliper-cli -- list
cargo run --release -p caliper-cli -- compare --all
cargo run --release -p caliper-cli -- export --all --format bundle --lang en --out .\reports
cargo run --release -p caliper-cli -- import-telemetry --batch latest --argus auto

# Variance, drift, and desktop stability regression gate
cargo run --release -p caliper-cli -- verify-regression --min-batches 3 --max-cv 2 --max-regression 2
```

Run `caliper-cli --help` for the full flag reference.

---

## Documentation

| Document | What it covers |
| :--- | :--- |
| [AGENTS.md](AGENTS.md) | Single entry point for AI coding assistants and architectural guardrails |
| [Benchmark methodology](docs/research/benchmark-methodology.md) | Survey of mainstream benchmarking platforms and Caliper's scientific principles |
| [System architecture](docs/architecture/overview.md) | Acyclic crate layering, execution pipeline, and UI conventions |
| [Scoring baselines](docs/architecture/scoring-baselines.md) | `caliper-ref-2026-v1` reference hardware, normalization formulas, and scenario weights |
| [Data schema (v1)](docs/architecture/data-schema.md) | Batch storage format, hardware fingerprint, and backward-compatibility rules |
| [Development roadmap](docs/roadmap/development-plan.md) | M0–M6 milestones and every work package |
| [AI-assisted workflow](docs/workflow/ai-dev-workflow.md) | Six-step iteration loop, verification gates, and multi-agent boundaries |
| [Conventional Commits](docs/workflow/conventional-commits.md) | Commit format, scope enumeration, and local hook validation |
| [Release checklist](docs/workflow/release-checklist.md) | Pre-release validation steps |
| [Third-party notices](THIRD-PARTY-NOTICES.md) | Dependency inventory, PawnIO.Modules attribution, and runtime interfaces |

---

## Acknowledgments

- **[Ray-lea/Argus](https://github.com/Ray-lea/Argus)** — architecture, interaction design, and the live-chart motion model that Caliper's desktop shell follows.
- **[Zed Industries / GPUI](https://github.com/zed-industries/zed) and GPUI Kit** — the native Rust UI foundation.
- **[namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)** — upstream of the embedded signed `AMDFamily17.bin` and `IntelMSR.bin` sensor modules.
- The Rust ecosystem crates listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

---

## License

- **Caliper source code** is dual-licensed under **MIT OR Apache-2.0** (see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)).
- **Embedded sensor modules** — unmodified official signed modules `AMDFamily17.bin` and `IntelMSR.bin` from [namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) (`v0.2.12`) are distributed under **LGPL-2.1-or-later** (full text at [`crates/caliper-telemetry/vendor/pawnio/COPYING`](crates/caliper-telemetry/vendor/pawnio/COPYING), shipped as `licenses/PawnIO-COPYING`). Caliper does **not** embed or distribute the `PawnIO.sys` kernel driver; it only speaks to the officially Microsoft-signed driver you have installed through `DeviceIoControl`.
- See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for the complete dependency attribution and dynamic runtime interfaces.
