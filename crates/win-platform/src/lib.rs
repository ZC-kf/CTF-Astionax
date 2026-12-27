mod dpapi;
mod net;
pub use dpapi::{protect, unprotect};
pub use net::{DownloadReply, Reply, download_to_file, http, http_stream};
use std::{fs::File, io, os::windows::io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetDriveTypeW, GetFileInformationByHandle, GetLogicalDrives,
};

/// Read identity on the already open handle. Never reopen a name to obtain the ID.
pub fn file_id(file: &File) -> io::Result<[u32; 3]> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The File is borrowed for this call and the output structure remains live.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok([
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ])
}

pub fn available_bytes(dir: &std::path::Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut n = 0;
    // The canonical local directory is terminated by a NUL and both buffers
    // live for the duration of this call. Unrequested outputs are optional.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut n, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n)
}

/// List available local drive roots with a friendly type label. Read-only and
/// Windows-only; drive probing does not touch files inside the volumes.
pub fn drive_roots() -> Vec<(String, String)> {
    let mask = unsafe { GetLogicalDrives() };
    let mut roots = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index as u8) as char;
        let path = format!("{letter}:\\");
        let wide: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        let label = match kind {
            3 => "本地磁盘",
            2 => "可移动磁盘",
            4 => "网络位置",
            5 => "光驱",
            6 => "内存盘",
            _ => "磁盘",
        };
        roots.push((path, format!("{label} ({letter}:)")));
    }
    roots
}
