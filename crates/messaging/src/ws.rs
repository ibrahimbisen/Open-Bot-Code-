//! Websocket client connections: `ws://` (local mock servers, tests) and `wss://` (TLS by hand with rustls on
//! the ring provider and the webpki roots, so no native TLS library is needed).
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio_tungstenite::WebSocketStream;

pub use tokio_tungstenite::tungstenite::Message;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub type WsStream = WebSocketStream<Box<dyn Io>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum WsConnectError {
    #[error("bad websocket address: {0}")]
    Address(String),
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("websocket handshake failed: {0}")]
    Handshake(String),
    #[error("timed out while connecting")]
    Timeout,
}

#[allow(deprecated)]
static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
});

/// Opens a websocket. Redirects are not followed.
pub async fn connect(address: &str) -> Result<WsStream, WsConnectError> {
    tokio::time::timeout(CONNECT_TIMEOUT, open(address))
        .await
        .map_err(|_| WsConnectError::Timeout)?
}

async fn open(address: &str) -> Result<WsStream, WsConnectError> {
    let url = url::Url::parse(address).map_err(|e| WsConnectError::Address(e.to_string()))?;
    let secure = match url.scheme() {
        "wss" => true,
        "ws" => false,
        other => return Err(WsConnectError::Address(format!("scheme {other}"))),
    };
    let host = url
        .host_str()
        .ok_or_else(|| WsConnectError::Address("no host".into()))?
        .to_string();
    let port = url.port().unwrap_or(if secure { 443 } else { 80 });
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| WsConnectError::Connect(e.to_string()))?;
    let _ = tcp.set_nodelay(true);
    let stream: Box<dyn Io> = if secure {
        let name = ServerName::try_from(host.clone())
            .map_err(|e| WsConnectError::Address(e.to_string()))?;
        let tls = TlsConnector::from(Arc::clone(&TLS))
            .connect(name, tcp)
            .await
            .map_err(|e| WsConnectError::Connect(e.to_string()))?;
        Box::new(tls)
    } else {
        Box::new(tcp)
    };
    let (socket, _) = tokio_tungstenite::client_async(address, stream)
        .await
        .map_err(|e| WsConnectError::Handshake(e.to_string()))?;
    Ok(socket)
}
