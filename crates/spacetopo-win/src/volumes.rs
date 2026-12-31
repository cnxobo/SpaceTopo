use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use spacetopo_core::VolumeMetrics;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    pub letter: char,
    pub root_path: String,
    pub label: String,
    pub filesystem: String,
    pub is_ntfs: bool,
    pub metrics: VolumeMetrics,
}

pub fn list_volumes() -> Vec<VolumeInfo> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for bit in 0..26u32 {
        if (mask & (1 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        if let Some(info) = query_volume_info(letter) {
            out.push(info);
        }
    }
    out
}

pub fn query_volume_info(letter: char) -> Option<VolumeInfo> {
    let letter = letter.to_ascii_uppercase();
    let root_path = format!("{letter}:\\");
    let wide_root: Vec<u16> = root_path.encode_utf16().chain(std::iter::once(0)).collect();

    // DRIVE_FIXED = 3, DRIVE_REMOVABLE = 2, DRIVE_REMOTE = 4
    let drive_type = unsafe { GetDriveTypeW(wide_root.as_ptr()) };
    if drive_type != 2 && drive_type != 3 && drive_type != 4 {
        return None;
    }

    let mut label_buf = [0u16; 261];
    let mut fs_buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            wide_root.as_ptr(),
            label_buf.as_mut_ptr(),
            label_buf.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_buf.as_mut_ptr(),
            fs_buf.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }

    let label = utf16_nul_to_string(&label_buf);
    let filesystem = utf16_nul_to_string(&fs_buf);
    let is_ntfs = filesystem.eq_ignore_ascii_case("NTFS");

    let metrics = query_volume_metrics(&root_path).unwrap_or_default();

    Some(VolumeInfo {
        letter,
        root_path,
        label,
        filesystem,
        is_ntfs,
        metrics,
    })
}

pub fn query_volume_metrics(root_path: &str) -> Option<VolumeMetrics> {
    let wide: Vec<u16> = root_path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_avail,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return None;
    }
    Some(VolumeMetrics {
        total_bytes: total,
        free_bytes: total_free,
        used_bytes: total.saturating_sub(total_free),
    })
}

fn utf16_nul_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len])
        .to_string_lossy()
        .into_owned()
}
