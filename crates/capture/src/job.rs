use super::*;
use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::JobObjects::*,
};

pub(super) struct Job(HANDLE);
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Job {
    // The job owns no inherited handles. Closing its sole handle on a crash
    // terminates the encoder instead of silently leaving a capture running.
    pub(super) fn attach(child: &std::process::Child) -> Result<Self> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let job = Job(handle);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&info) as u32,
            ) == 0
                || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(job)
    }
}
pub(super) fn free(dir: &Path) -> Result<u64> {
    let mut n = 0;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    // path is a live, null-terminated UTF-16 buffer for the duration of the call.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut n, null_mut(), null_mut()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(n)
}
