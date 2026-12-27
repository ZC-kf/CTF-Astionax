//! All pointers here are confined to synchronous Win32 calls. The pipe descriptor
//! is copied by CreateNamedPipeW. Process/token handles and LocalAlloc blocks use RAII.
use ccb_archive::Result;
use std::{
    ffi::{OsString, c_void},
    io,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::PathBuf,
    ptr::null_mut,
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree},
    Security::{Authorization::*, *},
    System::{Pipes::*, RemoteDesktop::ProcessIdToSessionId, Threading::*},
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn logon(process: HANDLE) -> Result<String> {
    let mut token = null_mut();
    // TokenLogonSid returns a TOKEN_GROUPS with exactly one SID for this logon.
    unsafe {
        checked(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
    }
    let token = Handle(token);
    let mut len = 0;
    unsafe {
        GetTokenInformation(token.0, TokenLogonSid, null_mut(), 0, &mut len);
    }
    if (len as usize) < size_of::<TOKEN_GROUPS>() || len > 65536 {
        return Err("无法读取 Windows 登录会话".into());
    }
    let mut aligned = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    let mut sid = null_mut();
    unsafe {
        checked(GetTokenInformation(
            token.0,
            TokenLogonSid,
            aligned.as_mut_ptr().cast(),
            len,
            &mut len,
        ))?;
        let groups = &*aligned.as_ptr().cast::<TOKEN_GROUPS>();
        if groups.GroupCount != 1 {
            return Err("登录身份不唯一".into());
        }
        checked(ConvertSidToStringSidW(groups.Groups[0].Sid, &mut sid))?;
    }
    let _sid = Local(sid.cast());
    // ConvertSidToStringSidW always returns a null-terminated string on success.
    let mut n = 0;
    unsafe {
        while *sid.add(n) != 0 {
            n += 1;
        }
        Ok(String::from_utf16(std::slice::from_raw_parts(sid, n))?)
    }
}
fn session(pid: u32) -> Result<u32> {
    let mut id = 0;
    unsafe {
        checked(ProcessIdToSessionId(pid, &mut id))?;
    }
    Ok(id)
}
pub fn pipe_name(id: &str) -> Result<String> {
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("工作区编号无效".into());
    }
    Ok(format!(
        r"\\.\pipe\CCB-Archive-1-{}-{id}",
        session(std::process::id())?
    ))
}
pub fn server(name: &str) -> Result<NamedPipeServer> {
    let sid = logon(unsafe { GetCurrentProcess() })?;
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})\0").encode_utf16().collect();
    let mut ptr = null_mut();
    unsafe {
        checked(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut ptr,
            null_mut(),
        ))?;
    }
    let _acl = Local(ptr);
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: ptr,
        bInheritHandle: 0,
    };
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1);
    Ok(unsafe {
        opts.create_with_security_attributes_raw(
            name,
            (&mut sa as *mut SECURITY_ATTRIBUTES).cast(),
        )?
    })
}
// Only the matching local executable may speak this operator protocol.
// External clients are deliberately not accepted on the operator pipe.
pub(super) struct Peer(Handle);
// SAFETY: Peer 独占一个进程句柄；Win32 进程句柄可在任意线程等待、查询与关闭，且所有权仍唯一。
unsafe impl Send for Peer {}
impl Peer {
    pub(super) fn active(&self) -> bool {
        // The retained process object stays valid across PID reuse. A failed
        // wait is never interpreted as evidence that the client is alive.
        unsafe { WaitForSingleObject(self.0.0, 0) == windows_sys::Win32::Foundation::WAIT_TIMEOUT }
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        let pid = unsafe { GetProcessId(self.0.0) };
        pid != 0 && pid == unsafe { GetProcessId(other.0.0) } && self.active() && other.active()
    }
}
pub fn peer<T: AsRawHandle>(pipe: &T, server_side: bool) -> Result<Peer> {
    let mut pid = 0;
    unsafe {
        checked(if server_side {
            GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid)
        } else {
            GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid)
        })?;
    }
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if raw.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let process = Handle(raw);
    if session(pid)? != session(std::process::id())?
        || logon(process.0)? != logon(unsafe { GetCurrentProcess() })?
    {
        return Err("登录会话不匹配".into());
    }
    let mut file = vec![0u16; 32768];
    let mut len = file.len() as u32;
    unsafe {
        checked(QueryFullProcessImageNameW(
            process.0,
            0,
            file.as_mut_ptr(),
            &mut len,
        ))?;
    }
    let path = PathBuf::from(OsString::from_wide(&file[..len as usize]));
    if path.canonicalize()? != std::env::current_exe()?.canonicalize()? {
        return Err("客户端程序不匹配".into());
    }
    Ok(Peer(process))
}
