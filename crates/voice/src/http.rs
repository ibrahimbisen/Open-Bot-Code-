//! HTTP for the voice services: model downloads (Electron's `net.fetch`: redirects followed, system proxy) and the
//! provider calls (Node's `fetch` with `redirect: "manual"`: no proxy). TLS is rustls on the ring provider with the platform's
//! certificate check (the system trust store, as Chromium and Node use), and the webpki roots when that check is not
//! available.
use futures_util::StreamExt;
use std::sync::{Arc, LazyLock};

pub static TLS: LazyLock<Arc<rustls::ClientConfig>> = LazyLock::new(|| Arc::new(tls_config()));

#[allow(deprecated)]
fn tls_config() -> rustls::ClientConfig {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = || {
        rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
    };
    match builder().with_platform_verifier() {
        Ok(config) => config.with_no_client_auth(),
        Err(_) => {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            builder().with_root_certificates(roots).with_no_client_auth()
        }
    }
}

fn client(redirects: reqwest::redirect::Policy) -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_backend_preconfigured(TLS.as_ref().clone()).redirect(redirects)
}

/// The client of the model downloads: redirects are followed, through the system proxy.
pub static DOWNLOADS: LazyLock<reqwest::Client> =
    LazyLock::new(|| client(reqwest::redirect::Policy::limited(20)).build().expect("HTTP client"));

/// The client of the provider calls: a redirect is an answer, and no proxy is used.
pub static CALLS: LazyLock<reqwest::Client> =
    LazyLock::new(|| client(reqwest::redirect::Policy::none()).no_proxy().build().expect("HTTP client"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFailure {
    TooLarge,
    Unreadable,
}

/// `readLimitedBody(response, limit)`: a declared or read size over `limit` is `TooLarge`.
pub async fn read_limited(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, BodyFailure> {
    let declared = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<f64>().ok());
    if declared.is_some_and(|declared| declared > limit as f64) {
        return Err(BodyFailure::TooLarge);
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| BodyFailure::Unreadable)?;
        if body.len() + chunk.len() > limit {
            return Err(BodyFailure::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub struct Multipart {
    boundary: String,
    body: Vec<u8>,
}

impl Multipart {
    /// A `FormData` body as undici writes it.
    pub fn new() -> Self {
        let digits: String = uuid::Uuid::new_v4().as_u128().to_string().chars().take(20).collect();
        Self { boundary: format!("----formdata-undici-0{digits}"), body: Vec::new() }
    }

    pub fn text(mut self, name: &str, value: &str) -> Self {
        self.head(&format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"));
        self.body.extend_from_slice(value.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n").as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self
    }

    pub fn file(mut self, name: &str, file_name: &str, content_type: &str, data: &[u8]) -> Self {
        self.head(&format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
        ));
        self.body.extend_from_slice(data);
        self.body.extend_from_slice(b"\r\n");
        self
    }

    fn head(&mut self, text: &str) {
        self.body.extend_from_slice(format!("--{}\r\n", self.boundary).as_bytes());
        self.body.extend_from_slice(text.as_bytes());
    }

    /// The content type and the body.
    pub fn finish(mut self) -> (String, Vec<u8>) {
        self.body.extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        (format!("multipart/form-data; boundary={}", self.boundary), self.body)
    }
}

impl Default for Multipart {
    fn default() -> Self {
        Self::new()
    }
}
