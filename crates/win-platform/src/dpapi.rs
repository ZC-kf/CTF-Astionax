//! 当前 Windows 用户的 DPAPI 封装：平台凭据只以密文落盘，不进入工作区与命令行历史。
use std::{io, ptr::null};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData,
};

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

fn taken(out: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if out.pbData.is_null() {
        return Err(io::Error::other("凭据加解密没有返回数据"));
    }
    // The buffer is owned by the allocator used by crypt32 and is copied before it is freed.
    let value = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe { LocalFree(out.pbData as *mut core::ffi::c_void) };
    Ok(value)
}

/// 仅当前 Windows 用户可解密（CurrentUser 范围，不带额外熵）。
pub fn protect(secret: &[u8]) -> io::Result<Vec<u8>> {
    if secret.is_empty() || secret.len() > 8192 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "凭据长度无效"));
    }
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok =
        unsafe { CryptProtectData(&blob(secret), null(), null(), null(), null(), 0, &mut out) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    taken(out)
}

pub fn unprotect(blob: &[u8]) -> io::Result<Vec<u8>> {
    if blob.is_empty() || blob.len() > 16384 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "凭据密文长度无效",
        ));
    }
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &self::blob(blob),
            std::ptr::null_mut(),
            null(),
            null(),
            null(),
            0,
            &mut out,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    taken(out)
}
