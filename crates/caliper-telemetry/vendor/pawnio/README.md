# Official Signed PawnIO.Modules (v0.2.12)

These unmodified signed PawnIO hardware-sensor bytecode modules come from the official upstream release:

- Repository: https://github.com/namazso/PawnIO.Modules
- Release tag: `0.2.12` (`release_0_2_12.zip`)
- License: **LGPL-2.1-or-later** (see [COPYING](./COPYING) in this directory)

| Module | Size (bytes) | SHA-256 | Purpose |
| :--- | ---: | :--- | :--- |
| `AMDFamily17.bin` | 10,652 | `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91` | AMD Zen 1–5 (Family 17h–1Ah) SMN thermal (Tctl/Tdie, CCD) and RAPL/APERF MSRs |
| `IntelMSR.bin` | 5,452 | `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12` | Intel Family 6 DTS thermal, RAPL power, and APERF MSRs |

Caliper communicates with the user's already-installed official Microsoft-signed `PawnIO` kernel driver (`\\?\GLOBALROOT\Device\PawnIO`) strictly via `DeviceIoControl`. Caliper does not embed or redistribute `PawnIO.sys`.
