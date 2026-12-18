//! Compatibility for the 0.8 two-executable updater. No desktop input is used.
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        System::Threading::*,
        UI::WindowsAndMessaging::*,
    },
    core::{Owned, PWSTR},
};
fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&path[..len as usize])))
    }
}
fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}
pub fn same_install_window(hwnd: HWND, dir: &Path) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    process_path(pid).is_some_and(|p| same_path(&p, &dir.join("wisp.exe")))
}
/// The compatibility copy only forwards or starts the adjacent real launcher.
pub fn dispatch(args: &[String]) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if !exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("wisp-settings.exe"))
    {
        return Ok(false);
    }
    let dir = exe
        .parent()
        .ok_or_else(|| crate::i18n::tr("Cannot find the Huangyee folder.").to_owned())?;
    unsafe {
        if let Ok(hwnd) = FindWindowW(crate::channel::LAUNCHER_CLASS, None)
            && same_install_window(hwnd, dir)
        {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            PostMessageW(
                Some(hwnd),
                crate::messages::WM_APP_SHOW,
                WPARAM(0),
                LPARAM(0),
            )
            .map_err(|e| e.to_string())?;
            return Ok(true);
        }
    }
    let mut command = std::process::Command::new(dir.join("huangyee.exe"));
    command.arg("--settings");
    if args.iter().any(|a| a == "--welcome") {
        command.arg("--welcome");
    } else if let Some(page) = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)) {
        command.args(["--page", page]);
    }
    command
        .spawn()
        .map_err(|e| crate::i18n::fmt("Cannot open Huangyee Settings: {e}", &[("e", &e)]))?;
    Ok(true)
}
