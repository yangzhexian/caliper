//! Opt-in Windows UAC privilege inspection and elevation relaunch (Argus pattern).
//!
//! Caliper always runs as a standard user by default. Users can explicitly opt in to
//! administrator privileges from Settings to unlock privileged ACPI / shared-memory hardware
//! thermal sensors. This module uses native Win32 token inspection (`OpenProcessToken` +
//! `GetTokenInformation`) and `ShellExecuteExW("runas")` directly on the current executable —
//! zero shell subprocesses.

use std::path::Path;
use thiserror::Error;

/// Command-line flag passed to an elevated relaunch to prevent auto-elevation loops if UAC
/// is restricted or misconfigured.
pub const NO_AUTO_ELEVATE_FLAG: &str = "--no-auto-elevate";

/// Errors returned when requesting administrator elevation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ElevationError {
    #[error("administrator elevation prompt was cancelled")]
    Cancelled,
    #[error("administrator elevation is only supported on Windows")]
    Unsupported,
    #[error("failed to relaunch as administrator: {0}")]
    Failed(String),
}

/// Returns `true` when the current process token holds elevated Windows administrator privileges.
///
/// Always returns `false` on non-Windows targets or if the token cannot be queried; never panics.
pub fn is_process_elevated() -> bool {
    imp::is_process_elevated()
}

/// Builds command-line arguments for an elevated relaunch, always attaching `--no-auto-elevate`
/// and forwarding an explicit `--data-dir` override when present.
pub fn build_relaunch_args(data_dir: Option<&Path>) -> Vec<String> {
    let mut args = vec![NO_AUTO_ELEVATE_FLAG.to_string()];
    if let Some(dir) = data_dir {
        let raw = dir.to_string_lossy();
        if !raw.trim().is_empty() {
            args.push("--data-dir".to_string());
            args.push(raw.into_owned());
        }
    }
    args
}

/// Formats command-line arguments using standard Windows `CommandLineToArgvW` quoting rules.
pub fn format_win32_args(args: &[String]) -> String {
    let mut out = String::new();
    for (idx, arg) in args.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        if !arg.is_empty()
            && !arg
                .chars()
                .any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"'))
        {
            out.push_str(arg);
            continue;
        }
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
    }
    out
}

/// Relaunches the current executable with the Windows `"runas"` UAC verb and the given arguments.
///
/// On success, the caller should exit the current (unelevated) process cleanly.
pub fn relaunch_as_administrator(args: &[String]) -> Result<(), ElevationError> {
    imp::relaunch_as_administrator(args)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{ElevationError, format_win32_args};
    use std::mem::{size_of, zeroed};
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub(super) fn is_process_elevated() -> bool {
        let mut token: HANDLE = ptr::null_mut();
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 || token.is_null() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned_len = 0u32;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned_len,
            )
        };
        unsafe {
            CloseHandle(token);
        }
        ok != 0 && elevation.TokenIsElevated != 0
    }

    pub(super) fn relaunch_as_administrator(args: &[String]) -> Result<(), ElevationError> {
        let exe = std::env::current_exe()
            .map_err(|e| ElevationError::Failed(format!("resolve executable path: {e}")))?;
        let exe_str = exe.to_string_lossy();
        let params_str = format_win32_args(args);

        let verb_w = to_wide_null("runas");
        let exe_w = to_wide_null(&exe_str);
        let params_w = to_wide_null(&params_str);

        let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOASYNC;
        sei.lpVerb = verb_w.as_ptr();
        sei.lpFile = exe_w.as_ptr();
        sei.lpParameters = if params_str.is_empty() {
            ptr::null()
        } else {
            params_w.as_ptr()
        };
        sei.nShow = SW_SHOWNORMAL;

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok != 0 {
            return Ok(());
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_CANCELLED {
            Err(ElevationError::Cancelled)
        } else {
            Err(ElevationError::Failed(format!("Win32 error {err}")))
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::ElevationError;

    pub(super) fn is_process_elevated() -> bool {
        false
    }

    pub(super) fn relaunch_as_administrator(_args: &[String]) -> Result<(), ElevationError> {
        Err(ElevationError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn builds_relaunch_args_with_loop_guard_and_optional_data_dir() {
        assert_eq!(build_relaunch_args(None), vec!["--no-auto-elevate"]);
        let custom = PathBuf::from(r"D:\Bench Data\Caliper");
        assert_eq!(
            build_relaunch_args(Some(&custom)),
            vec!["--no-auto-elevate", "--data-dir", r"D:\Bench Data\Caliper"]
        );
    }

    #[test]
    fn formats_win32_command_line_arguments_safely() {
        let simple = vec![
            "--no-auto-elevate".into(),
            "--data-dir".into(),
            "D:\\bench".into(),
        ];
        assert_eq!(
            format_win32_args(&simple),
            "--no-auto-elevate --data-dir D:\\bench"
        );

        let spaced = vec![
            "--no-auto-elevate".into(),
            "--data-dir".into(),
            r"C:\Program Files\Caliper Data\".into(),
        ];
        assert_eq!(
            format_win32_args(&spaced),
            r#"--no-auto-elevate --data-dir "C:\Program Files\Caliper Data\\""#
        );

        let quoted = vec![r#"say "hi""#.into(), String::new()];
        assert_eq!(format_win32_args(&quoted), r#""say \"hi\"" """#);
    }

    #[test]
    fn elevation_probe_never_panics() {
        let _elevated = is_process_elevated();
    }
}
