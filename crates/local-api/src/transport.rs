//! A fresh TLS identity for one running desktop. Clients trust the certificate
//! from that session's private discovery file before sending their bearer or body.

use std::{io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_rustls::{rustls, server::TlsStream, TlsAcceptor};

pub struct SessionIdentity {
    certificate: Vec<u8>,
    acceptor: TlsAcceptor,
}

impl std::fmt::Debug for SessionIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionIdentity").finish_non_exhaustive()
    }
}

/// Trust only the desktop identity published for this session.
///
/// The one client built outside `crates/network-policy` (docs/NETWORK_BOUNDARY.md).
/// It reaches only this machine's own local API: HTTPS to the certificate the
/// desktop published for this session, no built-in roots, no proxy, no redirects.
#[allow(clippy::disallowed_methods)]
pub fn client(certificate: &[u8]) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(certificate)?)
        .build()
}

impl SessionIdentity {
    pub fn generate() -> io::Result<Self> {
        let identity = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])
            .map_err(io::Error::other)?;
        let certificate = identity.cert.der().clone();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der());
        // Deprecated since rustls 0.23.48 for having no post-quantum key exchange.
        // This connection never leaves the computer, and the other provider,
        // aws-lc-rs, needs a C toolchain.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(vec![certificate.clone()], key.into())
            .map_err(io::Error::other)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            certificate: certificate.to_vec(),
            acceptor: Arc::new(config).into(),
        })
    }

    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    pub(crate) fn listen(self, listener: TcpListener) -> SessionListener {
        SessionListener {
            listener,
            acceptor: self.acceptor,
            handshakes: JoinSet::new(),
        }
    }
}

pub(crate) struct SessionListener {
    listener: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
}

impl axum::serve::Listener for SessionListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                ready = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    if let Some(Ok(Some(connection))) = ready { return connection; }
                }
                connection = axum::serve::Listener::accept(&mut self.listener), if self.handshakes.len() < 32 => {
                    let (stream, address) = connection;
                    let acceptor = self.acceptor.clone();
                    self.handshakes.spawn(async move {
                        let stream = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream)).await.ok()?.ok()?;
                        Some((stream, address))
                    });
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}
