use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, WAIT_TIMEOUT};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB, TCP_TABLE_OWNER_PID_CONNECTIONS,
};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

#[derive(Debug)]
pub(super) struct Process {
    pid: u32,
    handle: OwnedHandle,
}

impl Process {
    pub(super) fn capture(pid: u32) -> io::Result<Self> {
        // SAFETY: OpenProcess returns a new owned handle; OwnedHandle closes it exactly once.
        let handle = unsafe {
            OwnedHandle::from_raw_handle(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?.0)
        };
        Ok(Self { pid, handle })
    }

    pub(super) fn owns_connection(&self, server: u16, client: u16) -> io::Result<bool> {
        let mut bytes = 0;
        let mut table = Vec::<u32>::new();
        loop {
            let ptr = (!table.is_empty()).then(|| table.as_mut_ptr().cast());
            // SAFETY: a null buffer requests the size. Otherwise the allocated aligned buffer
            // covers at least 'bytes', including when the live table grows between calls.
            let result = unsafe {
                GetExtendedTcpTable(
                    ptr,
                    &mut bytes,
                    false,
                    u32::from(AF_INET.0),
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            if result == ERROR_INSUFFICIENT_BUFFER.0 {
                if bytes > 64 * 1024 * 1024 {
                    return Err(io::Error::other("TCP owner table exceeds limit"));
                }
                table.resize((bytes as usize).div_ceil(4), 0);
                continue;
            }
            if result != 0 {
                return Err(io::Error::from_raw_os_error(result as i32));
            }
            break;
        }
        let Some((&count, rows)) = table.split_first() else {
            return Ok(false);
        };
        if count as usize > std::mem::size_of_val(rows) / size_of::<MIB_TCPROW_OWNER_PID>() {
            return Err(io::Error::other("invalid TCP owner table size"));
        }
        // SAFETY: Windows supplies count consecutive DWORD-aligned TCP rows, with bounds checked above.
        let rows = unsafe {
            std::slice::from_raw_parts(rows.as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), count as usize)
        };
        let localhost = u32::from_ne_bytes([127, 0, 0, 1]);
        let owns = rows.iter().any(|row| {
            row.dwOwningPid == self.pid
                && row.dwState == MIB_TCP_STATE_ESTAB.0 as u32
                && row.dwLocalAddr == localhost
                && row.dwRemoteAddr == localhost
                && u16::from_be(row.dwLocalPort as u16) == server
                && u16::from_be(row.dwRemotePort as u16) == client
        });
        // SAFETY: the retained handle identifies the original child and stays valid across the wait.
        Ok(owns
            && unsafe { WaitForSingleObject(HANDLE(self.handle.as_raw_handle()), 0) }
                == WAIT_TIMEOUT)
    }
}
