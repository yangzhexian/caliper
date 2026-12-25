//! Embeds the Caliper Windows application icon, PE VERSIONINFO, and UTF-8 / PerMonitorV2 /
//! `asInvoker` application manifest into `caliper-desktop.exe` using native MSVC `rc.exe`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/caliper.ico");
    println!("cargo::rerun-if-changed=assets/caliper.manifest");
    println!("cargo::rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo::rerun-if-env-changed=RC");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources::embed();
    }
}

#[cfg(windows)]
mod windows_resources {
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub fn embed() {
        let manifest_dir = PathBuf::from(
            env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
        );
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR must be set"));
        let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
        let (maj, min, pat) = parse_version_triple(&pkg_version);

        let ico_path = manifest_dir.join("assets").join("caliper.ico");
        let manifest_path = manifest_dir.join("assets").join("caliper.manifest");
        assert!(
            ico_path.is_file(),
            "missing Windows icon asset: {}",
            ico_path.display()
        );
        assert!(
            manifest_path.is_file(),
            "missing Windows manifest asset: {}",
            manifest_path.display()
        );

        let rc_exe = find_rc_exe().expect(
            "failed to locate Windows SDK rc.exe; install Windows 10/11 SDK or set RC env var",
        );

        // `gpui-pre` embeds its own default `1 RT_MANIFEST` via `gpui.lib` (lacking UTF-8
        // activeCodePage). Shadowing `gpui.lib` in our crate's earlier native search path with an
        // empty compiled resource file prevents MSVC `CVT1100` duplicate-manifest link errors
        // while `caliper.manifest` preserves every GPUI requirement (asInvoker, PerMonitorV2,
        // SegmentHeap, Common-Controls v6) and adds UTF-8 activeCodePage + LongPathAware.
        let shadow_rc = out_dir.join("gpui_shadow.rc");
        let shadow_lib = out_dir.join("gpui.lib");
        fs::write(
            &shadow_rc,
            "/* intentionally empty: manifest is provided by caliper-desktop */\n",
        )
        .expect("failed to write gpui_shadow.rc");
        compile_rc(&rc_exe, &shadow_rc, &shadow_lib);
        println!("cargo::rustc-link-search=native={}", out_dir.display());

        let version_quad_csv = format!("{maj},{min},{pat},0");
        let file_version_str = format!("{maj}.{min}.{pat}.0");
        let rc_content = format!(
            concat!(
                "#pragma code_page(65001)\n",
                "\n",
                "1 ICON \"{ico}\"\n",
                "1 24 \"{manifest}\"\n",
                "\n",
                "1 VERSIONINFO\n",
                "FILEVERSION {quad}\n",
                "PRODUCTVERSION {quad}\n",
                "FILEFLAGSMASK 0x3fL\n",
                "FILEFLAGS 0x0L\n",
                "FILEOS 0x40004L\n",
                "FILETYPE 0x1L\n",
                "FILESUBTYPE 0x0L\n",
                "BEGIN\n",
                "    BLOCK \"StringFileInfo\"\n",
                "    BEGIN\n",
                "        BLOCK \"040904B0\"\n",
                "        BEGIN\n",
                "            VALUE \"CompanyName\", \"Caliper Contributors\\0\"\n",
                "            VALUE \"FileDescription\", \"Caliper - Hardware Benchmark & Multi-Batch Comparison\\0\"\n",
                "            VALUE \"FileVersion\", \"{file_ver}\\0\"\n",
                "            VALUE \"InternalName\", \"caliper-desktop\\0\"\n",
                "            VALUE \"LegalCopyright\", \"Copyright (c) 2026 Caliper Contributors (MIT OR Apache-2.0)\\0\"\n",
                "            VALUE \"OriginalFilename\", \"caliper-desktop.exe\\0\"\n",
                "            VALUE \"ProductName\", \"Caliper\\0\"\n",
                "            VALUE \"ProductVersion\", \"{prod_ver}\\0\"\n",
                "        END\n",
                "    END\n",
                "    BLOCK \"VarFileInfo\"\n",
                "    BEGIN\n",
                "        VALUE \"Translation\", 0x0409, 1200\n",
                "    END\n",
                "END\n",
            ),
            ico = escape_rc_path(&ico_path),
            manifest = escape_rc_path(&manifest_path),
            quad = version_quad_csv,
            file_ver = file_version_str,
            prod_ver = escape_rc_string(&pkg_version),
        );

        let rc_path = out_dir.join("caliper.rc");
        let res_path = out_dir.join("caliper.res");
        fs::write(&rc_path, rc_content).expect("failed to write generated caliper.rc");
        compile_rc(&rc_exe, &rc_path, &res_path);

        println!(
            "cargo::rustc-link-arg-bin=caliper-desktop={}",
            res_path.display()
        );
    }

    fn compile_rc(rc_exe: &Path, rc_input: &Path, res_output: &Path) {
        let output = Command::new(rc_exe)
            .args(["/nologo", "/c65001", "/fo"])
            .arg(res_output)
            .arg(rc_input)
            .output()
            .unwrap_or_else(|err| panic!("failed to invoke rc.exe at {}: {err}", rc_exe.display()));
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            panic!(
                "rc.exe failed compiling {} (status {}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
                rc_input.display(),
                output.status
            );
        }
    }

    fn parse_version_triple(version: &str) -> (u16, u16, u16) {
        let core = version.split('-').next().unwrap_or(version);
        let mut parts = core.split('.');
        let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        (major, minor, patch)
    }

    fn escape_rc_path(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\"\"")
    }

    fn escape_rc_string(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\"\"")
    }

    fn find_rc_exe() -> Option<PathBuf> {
        if let Ok(target) = env::var("TARGET") {
            let env_key = format!("RC_{}", target.replace('-', "_"));
            if let Some(p) = env::var_os(&env_key).map(PathBuf::from)
                && p.is_file()
            {
                return Some(p);
            }
        }
        if let Some(p) = env::var_os("RC").map(PathBuf::from)
            && p.is_file()
        {
            return Some(p);
        }

        if let Some(path_var) = env::var_os("PATH") {
            for dir in env::split_paths(&path_var) {
                let candidate = dir.join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("x86_64") => "x64",
            Ok("aarch64") => "arm64",
            Ok("x86") => "x86",
            _ => "x64",
        };

        let mut kit_roots = Vec::new();
        if let Some(sdk_dir) = env::var_os("WindowsSdkDir").map(PathBuf::from) {
            if let Some(sdk_ver) = env::var_os("WindowsSDKVersion") {
                let ver_trimmed = sdk_ver
                    .to_string_lossy()
                    .trim_matches(|c| c == '\\' || c == '/')
                    .to_string();
                let direct = sdk_dir
                    .join("bin")
                    .join(ver_trimmed)
                    .join(arch)
                    .join("rc.exe");
                if direct.is_file() {
                    return Some(direct);
                }
            }
            kit_roots.push(sdk_dir);
        }

        for (subkey, value) in [
            (
                "SOFTWARE\\Microsoft\\Windows Kits\\Installed Roots",
                "KitsRoot10",
            ),
            (
                "SOFTWARE\\WOW6432Node\\Microsoft\\Microsoft SDKs\\Windows\\v10.0",
                "InstallationFolder",
            ),
        ] {
            if let Some(root) = read_hklm_reg_string(subkey, value) {
                kit_roots.push(PathBuf::from(root));
            }
        }

        for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(pf) = env::var_os(env_key).map(PathBuf::from) {
                kit_roots.push(pf.join("Windows Kits").join("10"));
            }
        }

        for root in kit_roots {
            if let Some(found) = find_rc_in_kit_root(&root, arch) {
                return Some(found);
            }
        }

        None
    }

    fn find_rc_in_kit_root(root: &Path, arch: &str) -> Option<PathBuf> {
        let bin_dir = root.join("bin");
        let entries = fs::read_dir(&bin_dir).ok()?;
        let mut versions: Vec<(Vec<u32>, PathBuf)> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let nums: Vec<u32> = name
                    .split('.')
                    .map(|part| part.parse::<u32>().ok())
                    .collect::<Option<Vec<_>>>()?;
                let candidate = e.path().join(arch).join("rc.exe");
                candidate.is_file().then_some((nums, candidate))
            })
            .collect();
        versions.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, best)) = versions.pop() {
            return Some(best);
        }

        let legacy = bin_dir.join(arch).join("rc.exe");
        legacy.is_file().then_some(legacy)
    }

    fn read_hklm_reg_string(subkey: &str, value_name: &str) -> Option<String> {
        const HKEY_LOCAL_MACHINE: isize = -2147483646_isize; // 0x80000002
        const KEY_READ: u32 = 0x20019;
        const REG_SZ: u32 = 1;
        const REG_EXPAND_SZ: u32 = 2;

        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn RegOpenKeyExW(
                hkey: isize,
                lp_sub_key: *const u16,
                ul_options: u32,
                sam_desired: u32,
                phk_result: *mut isize,
            ) -> u32;
            fn RegQueryValueExW(
                hkey: isize,
                lp_value_name: *const u16,
                lp_reserved: *mut u32,
                lp_type: *mut u32,
                lp_data: *mut u8,
                lpcb_data: *mut u32,
            ) -> u32;
            fn RegCloseKey(hkey: isize) -> u32;
        }

        let wide_subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let wide_value: Vec<u16> = value_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let mut hkey: isize = 0;
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                wide_subkey.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if status != 0 {
            return None;
        }

        let mut val_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let size_status = unsafe {
            RegQueryValueExW(
                hkey,
                wide_value.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if size_status != 0 || byte_len == 0 || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
            unsafe { RegCloseKey(hkey) };
            return None;
        }

        let mut buf = vec![0u8; byte_len as usize];
        let read_status = unsafe {
            RegQueryValueExW(
                hkey,
                wide_value.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                buf.as_mut_ptr(),
                &mut byte_len,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if read_status != 0 {
            return None;
        }

        let utf16: Vec<u16> = buf[..byte_len as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .take_while(|&ch| ch != 0)
            .collect();
        let text = String::from_utf16_lossy(&utf16);
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}
