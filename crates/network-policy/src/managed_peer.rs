//! Authenticate the server end of each managed engine connection before writing to it.
use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use http_body_util::BodyExt as _;
use tokio::net::TcpStream;
use tokio::time::{timeout_at, Instant};

#[cfg(target_os = "linux")]
#[path = "managed_peer/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "managed_peer/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "managed_peer/windows.rs"]
mod platform;

#[derive(Debug)]
struct Identity {
    port: u16,
    process: platform::Process,
}

#[derive(Debug, Clone)]
pub struct ManagedPeer(Arc<Identity>);

impl PartialEq for ManagedPeer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ManagedPeer {}

fn registry() -> &'static Mutex<HashMap<u16, Weak<Identity>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<u16, Weak<Identity>>>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

impl ManagedPeer {
    /// Capture the identity while the launcher still holds the unreaped child.
    pub fn register(port: u16, pid: u32) -> io::Result<Self> {
        let peer = Arc::new(Identity {
            port,
            process: platform::Process::capture(pid)?,
        });
        let mut entries = registry()
            .lock()
            .map_err(|_| io::Error::other("engine registry unavailable"))?;
        entries.retain(|_, handle| handle.strong_count() > 0);
        entries.insert(port, Arc::downgrade(&peer));
        Ok(Self(peer))
    }

    /// Snapshot the expected process. An old client cannot silently follow a port to a new process.
    pub fn for_port(port: u16) -> io::Result<Self> {
        registry()
            .lock()
            .ok()
            .and_then(|entries| entries.get(&port)?.upgrade())
            .map(Self)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "no managed engine is registered on this port",
                )
            })
    }

    pub async fn connect(&self) -> io::Result<TcpStream> {
        let port = self.0.port;
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let client_port = stream.local_addr()?.port();
        let identity = self.0.clone();
        // A successful TCP connect can precede accept(). Give the child time to acquire its socket.
        tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            loop {
                if identity.process.owns_connection(port, client_port)? {
                    return Ok(());
                }
                if std::time::Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "the established connection does not belong to the managed engine",
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        })
        .await
        .map_err(io::Error::other)??;
        Ok(stream)
    }

    /// Use the verified socket itself, including for multipart uploads. There is no redirect,
    /// connection pool, proxy or reconnection between authentication and the write.
    pub async fn send(&self, builder: reqwest::RequestBuilder) -> io::Result<reqwest::Response> {
        let request = builder.build().map_err(io::Error::other)?;
        let url = request.url();
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port_or_known_default() != Some(self.0.port)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "managed engine address mismatch",
            ));
        }
        let deadline = Instant::now()
            + request
                .timeout()
                .copied()
                .unwrap_or(Duration::from_secs(300));
        let mut request: hyper::Request<reqwest::Body> =
            request.try_into().map_err(io::Error::other)?;
        let target = request
            .uri()
            .path_and_query()
            .cloned()
            .ok_or_else(|| io::Error::other("missing request target"))?;
        *request.uri_mut() = hyper::Uri::from(target);
        request.headers_mut().insert(
            hyper::header::HOST,
            format!("127.0.0.1:{}", self.0.port)
                .parse()
                .map_err(io::Error::other)?,
        );
        let response = timeout_at(deadline, async {
            let stream = self.connect().await?;
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream))
                    .await
                    .map_err(io::Error::other)?;
            tokio::spawn(connection);
            sender.send_request(request).await.map_err(io::Error::other)
        })
        .await??;

        Ok(response
            .map(|body| {
                let stream = futures::stream::try_unfold(
                    body.into_data_stream(),
                    move |mut data| async move {
                        use futures::StreamExt as _;
                        let chunk = timeout_at(deadline, data.next())
                            .await
                            .map_err(io::Error::from)?
                            .transpose()
                            .map_err(io::Error::other)?;
                        Ok::<_, io::Error>(chunk.map(|chunk| (chunk, data)))
                    },
                );
                reqwest::Body::wrap_stream(stream)
            })
            .into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "managed_peer/owner_tests.rs"]
mod owner_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod transport_tests {
    use super::*;
    use tokio::io::AsyncReadExt as _;

    #[tokio::test]
    async fn an_expired_identity_writes_no_http_bytes() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let expected = ManagedPeer::register(port, child.id()).unwrap();
        assert!(child.wait().unwrap().success());
        let observer = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.read(&mut [0; 64]).await.unwrap()
        });
        let request = crate::NetworkPolicy::new()
            .unwrap()
            .loopback(reqwest::Method::GET, port, "/health")
            .unwrap();
        assert!(expected.send(request).await.is_err());
        assert_eq!(observer.await.unwrap(), 0);
    }
}
