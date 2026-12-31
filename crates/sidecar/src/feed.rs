//! A file-shaped input whose reader can start before its content is available.

use std::io;
use std::os::windows::io::AsRawHandle;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::Win32::{Foundation::HANDLE, System::Pipes::GetNamedPipeClientProcessId};

#[derive(Debug)]
pub struct FileFeed {
    path: String,
    instances: [NamedPipeServer; 4],
}

impl FileFeed {
    /// Must be called inside a tokio runtime.
    pub fn create() -> io::Result<Self> {
        let token = kw_security::token::LocalApiToken::generate().map_err(io::Error::other)?;
        let path = format!(r"\\.\pipe\knegiswhisper-{}", token.expose());
        let instance = |first| {
            ServerOptions::new()
                .first_pipe_instance(first)
                .access_inbound(false)
                .reject_remote_clients(true)
                .create(&path)
        };
        let instances = [
            instance(true)?,
            instance(false)?,
            instance(false)?,
            instance(false)?,
        ];
        Ok(Self { path, instances })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Give `content` to each opening by `pid`, until no opening remains to serve.
    /// Keep this feed until the process has ended: closing a server after writing
    /// can discard bytes the reader has not read yet. Unused instances wait until
    /// the caller cancels this future when the process ends.
    pub async fn send(&self, pid: u32, content: &[u8]) {
        let [a, b, c, d] = &self.instances;
        tokio::join!(
            serve(a, pid, content),
            serve(b, pid, content),
            serve(c, pid, content),
            serve(d, pid, content)
        );
    }
}

async fn serve(pipe: &NamedPipeServer, pid: u32, mut content: &[u8]) {
    if pipe.connect().await.is_err() {
        return;
    }
    let mut client = 0;
    // SAFETY: The borrowed server owns a connected pipe handle throughout this
    // call, and `client` is a valid, writable process-id output.
    let verified =
        unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut client) };
    // Default pipe permissions let other local accounts open it for reading.
    // Only the intended process may receive the recording.
    if verified.is_err() || client != pid {
        let _ = pipe.disconnect();
        return;
    }
    while !content.is_empty() {
        if pipe.writable().await.is_err() {
            return;
        }
        match pipe.try_write(content) {
            Ok(0) => return,
            Ok(written) => content = content.get(written..).unwrap_or_default(),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            // The CLI's existence check closes without reading.
            Err(_) => return,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Read;

    #[tokio::test(flavor = "multi_thread")]
    async fn closed_probe_then_reader_gets_more_than_a_pipe_buffer() {
        let feed = FileFeed::create().unwrap();
        let path = feed.path().to_owned();
        let content = vec![37; 200_000];
        let length = content.len();
        let reader = tokio::task::spawn_blocking(move || {
            drop(std::fs::File::open(&path).unwrap());
            let mut reader = std::fs::File::open(path).unwrap();
            let mut received = vec![0; length];
            reader.read_exact(&mut received).unwrap();
            received
        });
        let received = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::select! {
                result = reader => result.unwrap(),
                () = feed.send(std::process::id(), &content) => panic!("unused instances must wait"),
            }
        }).await.unwrap();
        assert_eq!(received, content);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_pid_is_never_given_audio() {
        let feed = FileFeed::create().unwrap();
        let path = feed.path().to_owned();
        let reader = tokio::task::spawn_blocking(move || {
            let mut reader = std::fs::File::open(path).unwrap();
            let mut byte = [0];
            assert!(!matches!(reader.read(&mut byte), Ok(1)));
        });
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::select! {
                result = reader => result.unwrap(),
                () = feed.send(0, b"private audio") => panic!("unused instances must wait"),
            }
        })
        .await
        .unwrap();
    }
}
