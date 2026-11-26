use std::{fs, io, os::fd::AsRawFd};

#[derive(Debug)]
pub(super) struct Process(fs::File);

impl Process {
    pub(super) fn capture(pid: u32) -> io::Result<Self> {
        fs::File::open(format!("/proc/{pid}")).map(Self)
    }

    pub(super) fn owns_connection(&self, server: u16, client: u16) -> io::Result<bool> {
        let ipv4 = format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1]));
        let mapped = format!(
            "0000000000000000{:08X}{ipv4}",
            u32::from_ne_bytes([0, 0, 255, 255])
        );
        for (table, ip) in [
            ("/proc/self/net/tcp", ipv4),
            ("/proc/self/net/tcp6", mapped),
        ] {
            let contents = match fs::read_to_string(table) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            let local = format!("{ip}:{server:04X}");
            let remote = format!("{ip}:{client:04X}");
            for row in contents.lines().skip(1) {
                let mut fields = row.split_ascii_whitespace().skip(1);
                if fields.next() != Some(local.as_str())
                    || fields.next() != Some(remote.as_str())
                    || fields.next() != Some("01")
                {
                    continue;
                }
                let Some(inode) = fields.nth(5).filter(|inode| *inode != "0") else {
                    continue;
                };
                let expected = format!("socket:[{inode}]");
                // The proc directory handle pins this process instance even after its PID is recycled.
                for entry in fs::read_dir(format!("/proc/self/fd/{}/fd", self.0.as_raw_fd()))? {
                    if fs::read_link(entry?.path())
                        .is_ok_and(|target| target.as_os_str() == expected.as_str())
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}
