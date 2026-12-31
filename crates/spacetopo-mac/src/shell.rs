use std::path::Path;
use std::process::Command;

/// Reveals a file or folder in macOS Finder (`open -R`).
pub fn reveal_in_finder(path: &str) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

/// Moves paths to the macOS Trash using native NSFileManager via `trash` crate.
pub fn move_to_trash(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        trash::delete_all(paths).map_err(|e| format!("移入废纸篓失败：{e}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = paths;
        Err("move_to_trash is only supported on macOS".into())
    }
}

/// Probes whether the current process has macOS Full Disk Access (TCC).
/// Checks a TCC-protected directory (`~/Library/Safari` or `~/Library/Mail`);
/// returns `true` if readable or absent, `false` if explicitly `PermissionDenied`.
pub fn has_full_disk_access() -> bool {
    let Ok(home) = std::env::var("HOME") else {
        return true;
    };
    for rel in ["Library/Safari", "Library/Mail", "Library/Messages"] {
        let p = Path::new(&home).join(rel);
        if p.exists() {
            match std::fs::read_dir(&p) {
                Ok(_) => return true,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return false,
                Err(_) => continue,
            }
        }
    }
    true
}

/// Opens macOS System Settings directly to Privacy & Security -> Full Disk Access.
/// Returns `false` (does not terminate the running app).
pub fn open_full_disk_access_settings() -> bool {
    let _ = Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn();
    false
}
