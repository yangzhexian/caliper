# Third-Party Notices & License Attribution

Caliper itself is dual-licensed under the **MIT License** ([LICENSE-MIT](LICENSE-MIT)) or the **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE)), at your option.

Caliper bundles or links the following third-party software components and signed hardware-telemetry bytecode modules. Their respective licenses and source references are listed below.

---

## 1. Embedded LGPL-2.1-or-later Hardware Telemetry Modules

### PawnIO.Modules (v0.2.12)

- **Upstream repository**: https://github.com/namazso/PawnIO.Modules
- **Release tag**: `0.2.12` (`release_0_2_12.zip`)
- **License**: **GNU Lesser General Public License v2.1 or later (`LGPL-2.1-or-later`)**
- **Full license text**:
  - In source repository: [`crates/caliper-telemetry/vendor/pawnio/COPYING`](crates/caliper-telemetry/vendor/pawnio/COPYING)
  - In release distributions: `licenses/PawnIO-COPYING`

Caliper embeds the following two unmodified, officially signed PawnIO sensor modules:

| Module | Size (bytes) | SHA-256 | Purpose |
| :--- | ---: | :--- | :--- |
| `AMDFamily17.bin` | 10,652 | `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91` | AMD Zen 1–5 (Family 17h–1Ah) SMN thermal (Tctl/Tdie, CCD) and RAPL/APERF MSR telemetry |
| `IntelMSR.bin` | 5,452 | `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12` | Intel Family 6 DTS thermal, RAPL power, and APERF MSR telemetry |

**Scope & Compliance Notes**:
1. Caliper communicates strictly via `DeviceIoControl` with an already-installed official Microsoft-signed `PawnIO` kernel driver (`\\?\GLOBALROOT\Device\PawnIO`). **Caliper does not embed, install, or redistribute `PawnIO.sys`.**
2. In accordance with LGPL-2.1, the full source code of Caliper (which allows replacing or rebuilding the embedded module files under `crates/caliper-telemetry/vendor/pawnio/`) and the unmodified upstream `PawnIO.Modules` source code are publicly available.

---

## 2. Key Rust Crate Dependencies

| Component | Version | License | Upstream Repository | Role in Caliper |
| :--- | :--- | :--- | :--- | :--- |
| `gpui-kit` | `0.11.0` | `Apache-2.0` | https://github.com/longbridge/gpui-kit | Native desktop UI framework, layout, components, and theming |
| `gpui-pre` | `0.3.14` | `Apache-2.0` | https://github.com/zed-industries/zed | GPU-accelerated native windowing & D3D11 rendering backend |
| `wgpu` | `31.x` | `MIT OR Apache-2.0` | https://github.com/gfx-rs/wgpu | Cross-vendor DX12/Vulkan GPU compute benchmark backend |
| `resvg` | `0.49.x` | `Apache-2.0 OR MIT` | https://github.com/linebender/resvg | SVG-to-PNG chart rasterization for comparison report exports |
| `tiny-skia` | `0.11.x` | `BSD-3-Clause` | https://github.com/RazrFalcon/tiny-skia | 2D software rasterizer used by `resvg` |
| `windows` / `windows-sys` | `0.61.x` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs | Native Win32/PDH/DXGI/SetupAPI/Direct I/O bindings |
| `serde` / `serde_json` | `1.x` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde | Schema v1 batch & preset serialization |
| `thiserror` | `2.x` | `MIT OR Apache-2.0` | https://github.com/dtolnay/thiserror | Structured error types |
| `time` | `0.3.x` | `MIT OR Apache-2.0` | https://github.com/time-rs/time | RFC 3339 UTC timestamps and time-window correlation |
| `bytemuck` | `1.x` | `Zlib OR Apache-2.0 OR MIT` | https://github.com/Lokathor/bytemuck | Zero-copy GPU buffer casting |
| `pollster` | `1.x` | `MIT OR Apache-2.0` | https://github.com/zesterer/pollster | Minimal blocking future executor for `wgpu` initialization |
| `sys-locale` | `0.3.x` | `MIT OR Apache-2.0` | https://github.com/1Password/sys-locale | OS UI locale detection (English / Simplified Chinese) |

For the complete transitive dependency tree and exact resolved crate versions, see `Cargo.lock` in the source repository.

---

## 3. Optional Runtime Vendor Interfaces (Not Bundled)

At runtime, Caliper may dynamically load standard vendor libraries already present on the user's Windows system via `LoadLibraryW`:

- **NVIDIA Management Library (NVML)** (`nvml.dll`, shipped with NVIDIA GeForce / Studio / Quadro drivers)
- **AMD Display Library (ADL)** (`atiadlxx.dll`, shipped with AMD Software: Adrenalin Edition drivers)
- **PawnIO Driver** (`\\?\GLOBALROOT\Device\PawnIO`, optional user-installed official signed driver from https://pawnio.eu/)

None of these vendor drivers or DLLs are bundled in Caliper's repository or release packages.
