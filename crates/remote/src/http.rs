//! Tiny HTTP/1.1 client for the local Sunshine (HTTPS, pinned certificate) and Moonlight Web (plain HTTP) services.
//! One request per connection (`Connection: close`). The body is read step by step so the pairing stream can be followed.
//! Port of `httpsResponseEffect` / `sunshineTlsOptionsEffect` / `requestStreamEffect` in sunshine-moonlight-runtime.ts.

use base64::Engine;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerifier};
use tokio_rustls::rustls::crypto::{CryptoProvider, ring};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HEAD: usize = 64 * 1024;
/// Largest JSON body we accept (the services only send small documents).
pub const MAX_BODY: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("{0}")]
    Io(String),
    #[error("The remote desktop service did not answer in time.")]
    Timeout,
    #[error("Sunshine presented an unexpected TLS certificate.")]
    TlsUnexpected,
    #[error("bad HTTP response: {0}")]
    Protocol(String),
}

impl From<io::Error> for HttpError {
    fn from(e: io::Error) -> Self {
        // The pin check fails inside the handshake; rustls wraps it in an io error.
        if e.to_string().contains("unexpected TLS certificate") {
            return HttpError::TlsUnexpected;
        }
        HttpError::Io(e.to_string())
    }
}

/// PEM text to the DER bytes of its first CERTIFICATE block (what `new X509Certificate(pem).raw` gives in TS).
pub fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let start = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = pem[start..].find("-----END CERTIFICATE-----")? + start;
    let body: String = pem[start..end].chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

pub async fn load_pinned(path: &Path) -> Result<Vec<u8>, HttpError> {
    let text = tokio::fs::read_to_string(path).await?;
    pem_to_der(&text).ok_or_else(|| HttpError::Io(format!("{} holds no certificate", path.display())))
}

#[derive(Debug)]
struct PinVerifier {
    der: Vec<u8>,
    provider: Arc<CryptoProvider>,
}

fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<tokio_rustls::rustls::client::danger::ServerCertVerified, TlsError> {
        if same_bytes(end_entity.as_ref(), &self.der) {
            Ok(tokio_rustls::rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(TlsError::General("unexpected TLS certificate".into()))
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        tokio_rustls::rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        tokio_rustls::rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn connector(der: Vec<u8>) -> Result<TlsConnector, HttpError> {
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| HttpError::Io(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinVerifier { der, provider }))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub basic_auth: Option<(String, String)>,
    /// DER of the only certificate to accept; `None` means plain HTTP.
    pub pinned_der: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
}

enum Body {
    Length(u64),
    Chunked { remaining: u64 },
    UntilClose,
    Done,
}

pub struct Response {
    pub status: u16,
    reader: BufReader<Box<dyn Stream>>,
    body: Body,
    idle: Duration,
}

pub async fn request(port: u32, req: Request) -> Result<Response, HttpError> {
    let limit = req.timeout.unwrap_or(DEFAULT_TIMEOUT);
    tokio::time::timeout(limit, send(port, req, limit)).await.map_err(|_| HttpError::Timeout)?
}

async fn send(port: u32, req: Request, idle: Duration) -> Result<Response, HttpError> {
    let port = u16::try_from(port).map_err(|_| HttpError::Io("port out of range".into()))?;
    let tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut stream: Box<dyn Stream> = match &req.pinned_der {
        Some(der) => {
            let name = ServerName::try_from("127.0.0.1").map_err(|e| HttpError::Io(e.to_string()))?.to_owned();
            Box::new(connector(der.clone())?.connect(name, tcp).await?)
        }
        None => Box::new(tcp),
    };
    let mut head = format!("{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n", req.method, req.path);
    if let Some((user, password)) = &req.basic_auth {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        head.push_str(&format!("Authorization: Basic {token}\r\n"));
    }
    for (k, v) in &req.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(body) = &req.body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if let Some(body) = &req.body {
        stream.write_all(body).await?;
    }
    stream.flush().await?;
    let mut reader = BufReader::new(stream);
    let status_line = read_line(&mut reader).await?;
    let status = status_line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or_else(|| HttpError::Protocol(status_line.clone()))?;
    let (mut length, mut chunked, mut total) = (None, false, 0usize);
    loop {
        let line = read_line(&mut reader).await?;
        total += line.len();
        if total > MAX_HEAD {
            return Err(HttpError::Protocol("headers too large".into()));
        }
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = v.trim().parse::<u64>().ok(),
                "transfer-encoding" => chunked = v.to_ascii_lowercase().contains("chunked"),
                _ => {}
            }
        }
    }
    let no_body = status == 204 || status == 304 || (100..200).contains(&status) || req.method == "HEAD";
    let body = if no_body {
        Body::Done
    } else if chunked {
        Body::Chunked { remaining: 0 }
    } else if let Some(n) = length {
        if n == 0 { Body::Done } else { Body::Length(n) }
    } else {
        Body::UntilClose
    };
    Ok(Response { status, reader, body, idle })
}

async fn read_line<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Result<String, HttpError> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        return Err(HttpError::Protocol("connection closed".into()));
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

impl Response {
    /// Next piece of body bytes; `None` at the end. Each wait is limited by the request timeout (idle timeout, like the TS socket timeout).
    pub async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        let idle = self.idle;
        tokio::time::timeout(idle, self.next_inner()).await.map_err(|_| HttpError::Timeout)?
    }

    async fn next_inner(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        let mut buf = vec![0u8; 8192];
        loop {
            match &mut self.body {
                Body::Done => return Ok(None),
                Body::Length(left) => {
                    let want = usize::try_from((*left).min(buf.len() as u64)).unwrap_or(buf.len());
                    let n = self.reader.read(&mut buf[..want]).await?;
                    if n == 0 {
                        return Err(HttpError::Protocol("body ended early".into()));
                    }
                    *left -= n as u64;
                    if *left == 0 {
                        self.body = Body::Done;
                    }
                    buf.truncate(n);
                    return Ok(Some(buf));
                }
                Body::UntilClose => {
                    let n = self.reader.read(&mut buf).await?;
                    if n == 0 {
                        self.body = Body::Done;
                        return Ok(None);
                    }
                    buf.truncate(n);
                    return Ok(Some(buf));
                }
                Body::Chunked { remaining } => {
                    if *remaining == 0 {
                        let size_line = read_line(&mut self.reader).await?;
                        let size_text = size_line.split(';').next().unwrap_or("").trim().to_string();
                        let size = u64::from_str_radix(&size_text, 16).map_err(|_| HttpError::Protocol(format!("bad chunk size {size_text}")))?;
                        if size == 0 {
                            while !read_line(&mut self.reader).await?.is_empty() {}
                            self.body = Body::Done;
                            return Ok(None);
                        }
                        self.body = Body::Chunked { remaining: size };
                        continue;
                    }
                    let want = usize::try_from((*remaining).min(buf.len() as u64)).unwrap_or(buf.len());
                    let n = self.reader.read(&mut buf[..want]).await?;
                    if n == 0 {
                        return Err(HttpError::Protocol("chunk ended early".into()));
                    }
                    *remaining -= n as u64;
                    if *remaining == 0 {
                        read_line(&mut self.reader).await?;
                    }
                    buf.truncate(n);
                    return Ok(Some(buf));
                }
            }
        }
    }

    /// Whole body (up to `MAX_BODY`).
    pub async fn bytes(&mut self) -> Result<Vec<u8>, HttpError> {
        let mut out = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            out.extend_from_slice(&chunk);
            if out.len() > MAX_BODY {
                return Err(HttpError::Protocol("response too large".into()));
            }
        }
        Ok(out)
    }

    /// Read and throw away the body (TS `response.resume()`); errors are ignored by callers that only need the status.
    pub async fn drain(&mut self) -> Result<(), HttpError> {
        while self.next_chunk().await?.is_some() {}
        Ok(())
    }
}
