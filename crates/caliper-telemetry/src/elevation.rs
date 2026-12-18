//! Opt-in Windows UAC privilege inspection and elevation relaunch (Argus pattern).
//!
//! Caliper always runs as a standard user by default. Users can explicitly opt in to
//! administrator privileges from Settings to unlock privileged hardware thermal sensors
//! (PawnIO, HWiNFO Shared Memory, ACPI). This module uses native Win32 token inspection
//! (`OpenProcessToken` + `GetTokenInformation`) and `ShellExecuteExW("runas")` directly on
//! the current executable inside a dedicated STA COM apartment — zero shell subprocesses.

use std::path::Path;
use thiserror::Error;

/// Command-line flag passed to an elevated relaunch to prevent auto-elevation loops if UAC
/// is restricted or misconfigured.
pub const NO_AUTO_ELEVATE_FLAG: &str = "--no-auto-elevate";

/// Official PawnIO driver website opened when the user chooses to install/update PawnIO.
pub const PAWNIO_DOWNLOAD_URL: &str = "https://pawnio.eu/";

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

/// Captures the current foreground window handle as an opaque integer so a worker thread can
/// anchor a Windows UAC dialog directly over the active Caliper window.
pub fn capture_foreground_hwnd() -> isize {
    imp::capture_foreground_hwnd()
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
/// Captures the foreground window automatically; prefer [`relaunch_as_administrator_with_hwnd`]
/// when invoking from a background worker thread so the UAC prompt stays anchored to the UI window.
pub fn relaunch_as_administrator(args: &[String]) -> Result<(), ElevationError> {
    relaunch_as_administrator_with_hwnd(args, capture_foreground_hwnd())
}

/// Relaunches the current executable with `"runas"` anchored to `owner_hwnd`, initializing a
/// dedicated COM STA apartment as required by `ShellExecuteExW`.
pub fn relaunch_as_administrator_with_hwnd(
    args: &[String],
    owner_hwnd: isize,
) -> Result<(), ElevationError> {
    imp::relaunch_as_administrator(args, owner_hwnd)
}

/// Opens an `https://` URL in the user's default browser via Win32 `ShellExecuteExW("open")`
/// without spawning any shell subprocess.
pub fn open_external_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("only https:// URLs are allowed".to_string());
    }
    imp::open_external_url(url)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{ElevationError, format_win32_args};
    use std::mem::{size_of, zeroed};
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, HWND,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};

    struct StaComGuard(bool);

    impl StaComGuard {
        fn enter() -> Self {
            let hr = unsafe {
                CoInitializeEx(
                    ptr::null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                )
            };
            // S_OK (0) or S_FALSE (1) means we must balance with CoUninitialize.
            Self(hr >= 0)
        }
    }

    impl Drop for StaComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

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

    pub(super) fn capture_foreground_hwnd() -> isize {
        unsafe { GetForegroundWindow() as isize }
    }

    pub(super) fn relaunch_as_administrator(
        args: &[String],
        owner_hwnd: isize,
    ) -> Result<(), ElevationError> {
        let exe = std::env::current_exe()
            .map_err(|e| ElevationError::Failed(format!("resolve executable path: {e}")))?;
        let exe_str = exe.to_string_lossy().into_owned();
        let dir_str = exe.parent().map(|p| p.to_string_lossy().into_owned());
        let params_str = format_win32_args(args);

        let _com = StaComGuard::enter();
        let verb_w = to_wide_null("runas");
        let exe_w = to_wide_null(&exe_str);
        let dir_w = dir_str.as_deref().map(to_wide_null);
        let params_w = to_wide_null(&params_str);

        let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS;
        sei.hwnd = owner_hwnd as HWND;
        sei.lpVerb = verb_w.as_ptr();
        sei.lpFile = exe_w.as_ptr();
        sei.lpParameters = if params_str.is_empty() {
            ptr::null()
        } else {
            params_w.as_ptr()
        };
        sei.lpDirectory = dir_w.as_ref().map_or(ptr::null(), Vec::as_ptr);
        sei.nShow = SW_SHOWNORMAL;

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok != 0 {
            if !sei.hProcess.is_null() {
                unsafe { CloseHandle(sei.hProcess) };
            }
            return Ok(());
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_CANCELLED {
            Err(ElevationError::Cancelled)
        } else {
            Err(ElevationError::Failed(format!("Win32 error {err}")))
        }
    }

    pub(super) fn open_external_url(url: &str) -> Result<(), String> {
        let _com = StaComGuard::enter();
        let verb_w = to_wide_null("open");
        let url_w = to_wide_null(url);
        let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOASYNC;
        sei.hwnd = unsafe { GetForegroundWindow() };
        sei.lpVerb = verb_w.as_ptr();
        sei.lpFile = url_w.as_ptr();
        sei.nShow = SW_SHOWNORMAL;
        if unsafe { ShellExecuteExW(&mut sei) } != 0 {
            Ok(())
        } else {
            Err(format!("Win32 error {}", unsafe { GetLastError() }))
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

    pub(super) fn capture_foreground_hwnd() -> isize {
        0
    }

    pub(super) fn relaunch_as_administrator(
        _args: &[String],
        _owner_hwnd: isize,
    ) -> Result<(), ElevationError> {
        Err(ElevationError::Unsupported)
    }

    pub(super) fn open_external_url(_url: &str) -> Result<(), String> {
        Err("unsupported platform".to_string())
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
    fn elevation_probe_and_url_guard_never_panic() {
        let _elevated = is_process_elevated();
        let _hwnd = capture_foreground_hwnd();
        assert!(open_external_url("http://insecure.example").is_err());
    }
}
