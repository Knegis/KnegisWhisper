use std::{
    io,
    os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
};

unsafe extern "C" {
    fn kw_watch_engine(pid: i32) -> i32;
    fn kw_engine_owns_connection(pid: i32, watch: i32, server: u16, client: u16) -> i32;
}

#[derive(Debug)]
pub(super) struct Process {
    pid: i32,
    watch: OwnedFd,
}

impl Process {
    pub(super) fn capture(pid: u32) -> io::Result<Self> {
        let pid = i32::try_from(pid).map_err(io::Error::other)?;
        // SAFETY: captures a new owned kqueue fd for this still-unreaped child.
        let fd = unsafe { kw_watch_engine(pid) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pid,
            // SAFETY: the successful call returned a fresh descriptor. Transfer ownership exactly once.
            watch: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }
    pub(super) fn owns_connection(&self, server: u16, client: u16) -> io::Result<bool> {
        // SAFETY: watch remains open throughout the call and the helper borrows it.
        match unsafe { kw_engine_owns_connection(self.pid, self.watch.as_raw_fd(), server, client) }
        {
            -1 => Err(io::Error::last_os_error()),
            result => Ok(result == 1),
        }
    }
}
