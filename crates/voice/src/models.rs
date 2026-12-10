//! `VoiceModelService` (src/main/voice-model-service.ts): the files of one downloaded model, their check (size and
//! SHA-256, cached by size and modification time), the download with progress, cancel, remove, and the status events.
use crate::contract::{ModelFile, model_files};
use crate::error::{VoiceError, VoiceResult};
use crate::text;
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use tokio_util::sync::CancellationToken;

const DOWNLOAD_STALL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Missing,
    Downloading,
    Ready,
    Error,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Missing => "missing",
            Phase::Downloading => "downloading",
            Phase::Ready => "ready",
            Phase::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStatus {
    pub model_id: String,
    pub phase: Phase,
    pub progress: Option<u32>,
    pub message: Option<String>,
}

impl ModelStatus {
    pub fn new(model_id: &str, phase: Phase, progress: Option<u32>, message: Option<String>) -> Self {
        Self { model_id: model_id.to_owned(), phase, progress, message }
    }

    pub fn to_json(&self) -> Value {
        json!({ "modelId": self.model_id, "phase": self.phase.name(), "progress": self.progress, "message": self.message })
    }
}

pub type StatusListener = Arc<dyn Fn(&ModelStatus) + Send + Sync>;
pub type UrlRewrite = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Shared_ = Shared<BoxFuture<'static, VoiceResult<ModelStatus>>>;

struct Inner {
    phase: Phase,
    progress: Option<u32>,
    message: Option<String>,
    verified: HashMap<String, (u64, SystemTime)>,
    preparation: Option<(u64, Shared_)>,
    removal: Option<(u64, Shared_)>,
    abort: Option<CancellationToken>,
    stopping: bool,
    cancelled: bool,
    generation: u64,
}

pub struct ModelService {
    pub model_id: String,
    directory: PathBuf,
    files: Vec<ModelFile>,
    retired: Vec<String>,
    total_bytes: u64,
    listener: StatusListener,
    rewrite: Option<UrlRewrite>,
    inner: Mutex<Inner>,
}

enum DownloadFailure {
    Aborted,
    Failed(String),
}

impl ModelService {
    pub fn new(model_id: &str, directory: PathBuf, listener: StatusListener, rewrite: Option<UrlRewrite>) -> Arc<Self> {
        let data = model_files(model_id);
        Self::with_files(model_id, directory, data.files.clone(), data.retired.clone(), listener, rewrite)
    }

    pub fn with_files(
        model_id: &str,
        directory: PathBuf,
        files: Vec<ModelFile>,
        retired: Vec<String>,
        listener: StatusListener,
        rewrite: Option<UrlRewrite>,
    ) -> Arc<Self> {
        let total_bytes = files.iter().map(|file| file.bytes).sum();
        Arc::new(Self {
            model_id: model_id.to_owned(),
            directory,
            files,
            retired,
            total_bytes,
            listener,
            rewrite,
            inner: Mutex::new(Inner {
                phase: Phase::Missing,
                progress: None,
                message: None,
                verified: HashMap::new(),
                preparation: None,
                removal: None,
                abort: None,
                stopping: false,
                cancelled: false,
                generation: 0,
            }),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn copy(&self) -> ModelStatus {
        let inner = self.lock();
        ModelStatus::new(&self.model_id, inner.phase, inner.progress, inner.message.clone())
    }

    fn set_status(&self, phase: Phase, progress: Option<u32>, message: Option<String>) {
        {
            let mut inner = self.lock();
            inner.phase = phase;
            inner.progress = progress;
            inner.message = message;
        }
        (self.listener)(&self.copy());
    }

    /// `getStatus()`: the kept status while a download or a removal runs, else a fresh check (which also goes out as
    /// a status event).
    pub async fn get_status(self: &Arc<Self>) -> VoiceResult<ModelStatus> {
        let busy = {
            let inner = self.lock();
            inner.phase == Phase::Downloading || inner.removal.is_some()
        };
        if busy {
            return Ok(self.copy());
        }
        self.read_status().await
    }

    async fn read_status(self: &Arc<Self>) -> VoiceResult<ModelStatus> {
        let ready = self.is_complete().await?;
        self.set_status(if ready { Phase::Ready } else { Phase::Missing }, ready.then_some(100), None);
        Ok(self.copy())
    }

    async fn is_complete(self: &Arc<Self>) -> VoiceResult<bool> {
        for file in &self.files {
            if !self.is_verified(file).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn is_verified(self: &Arc<Self>, file: &ModelFile) -> VoiceResult<bool> {
        let path = self.directory.join(&file.name);
        if !path.exists() {
            self.lock().verified.remove(&file.name);
            return Ok(false);
        }
        let (size, modified) = stat(&path)?;
        {
            let mut inner = self.lock();
            if inner.verified.get(&file.name) == Some(&(size, modified)) {
                return Ok(true);
            }
            inner.verified.remove(&file.name);
        }
        if size != file.bytes {
            return Ok(false);
        }
        let expected = file.sha256.clone();
        let hashed = path.clone();
        let matches = tokio::task::spawn_blocking(move || sha256_of(&hashed).map(|digest| digest == expected))
            .await
            .map_err(|error| VoiceError::new(error.to_string()))?
            .map_err(|error| VoiceError::io(&error, "open", &path))?;
        if !matches {
            return Ok(false);
        }
        self.lock().verified.insert(file.name.clone(), (size, modified));
        Ok(true)
    }

    /// `removeRetiredFiles()`: old files of a complete model.
    pub async fn remove_retired_files(self: &Arc<Self>) -> VoiceResult<()> {
        let retired: Vec<PathBuf> =
            self.retired.iter().map(|name| self.directory.join(name)).filter(|path| path.exists()).collect();
        if retired.is_empty() {
            return Ok(());
        }
        if self.files.iter().any(|file| !self.directory.join(&file.name).exists()) {
            return Ok(());
        }
        if !self.is_complete().await? {
            return Ok(());
        }
        for path in retired {
            codebot_services::fsutil::remove_file(&path).map_err(|error| VoiceError::io(&error, "rm", &path))?;
        }
        Ok(())
    }

    /// `prepare()`: downloads what is missing; callers during a download share it.
    pub async fn prepare(self: &Arc<Self>) -> VoiceResult<ModelStatus> {
        let removal = self.lock().removal.as_ref().map(|(_, task)| task.clone());
        if let Some(removal) = removal {
            let _ = removal.await;
        }
        let task = {
            let mut inner = self.lock();
            match &inner.preparation {
                Some((_, task)) => task.clone(),
                None => {
                    inner.cancelled = false;
                    inner.generation += 1;
                    let generation = inner.generation;
                    let service = Arc::clone(self);
                    let handle = tokio::spawn(async move {
                        let result = service.run_preparation().await;
                        let mut inner = service.lock();
                        if inner.preparation.as_ref().is_some_and(|(mine, _)| *mine == generation) {
                            inner.preparation = None;
                            inner.abort = None;
                        }
                        result
                    });
                    let task = joined(handle);
                    inner.preparation = Some((generation, task.clone()));
                    task
                }
            }
        };
        task.await
    }

    async fn run_preparation(self: &Arc<Self>) -> VoiceResult<ModelStatus> {
        if self.is_complete().await? {
            if self.lock().phase != Phase::Ready {
                self.set_status(Phase::Ready, Some(100), None);
            }
            return Ok(self.copy());
        }
        let (stopping, cancelled) = {
            let inner = self.lock();
            (inner.stopping, inner.cancelled)
        };
        if stopping {
            self.set_status(Phase::Error, None, Some(text::text("error.voice.downloadStopped")));
            return Ok(self.copy());
        }
        if cancelled {
            self.set_status(Phase::Missing, None, None);
            return Ok(self.copy());
        }
        let token = CancellationToken::new();
        self.lock().abort = Some(token.clone());
        self.set_status(Phase::Downloading, Some(0), None);
        let downloaded = self.download_all(&token).await;
        token.cancel();
        match downloaded {
            Ok(()) => {
                if let Err(error) = self.remove_retired_files().await {
                    tracing::warn!(model = %self.model_id, reason = %failure_reason(&error.message), "could not remove the old files of the model");
                }
            }
            Err(failure) => {
                if self.lock().cancelled {
                    self.set_status(Phase::Missing, None, None);
                } else {
                    let stopped = matches!(failure, DownloadFailure::Aborted);
                    if let DownloadFailure::Failed(reason) = &failure {
                        tracing::warn!(model = %self.model_id, reason = %failure_reason(reason), "could not download the model");
                    }
                    let key = if stopped { "error.voice.downloadStopped" } else { "error.voice.downloadFailed" };
                    self.set_status(Phase::Error, None, Some(text::text(key)));
                }
            }
        }
        Ok(self.copy())
    }

    async fn download_all(self: &Arc<Self>, token: &CancellationToken) -> Result<(), DownloadFailure> {
        let directory = self.directory.clone();
        codebot_services::fsutil::create_dir_private(&directory).map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
        let mut completed: u64 = 0;
        for file in self.files.clone() {
            let path = self.directory.join(&file.name);
            let verified = self.is_verified(&file).await.map_err(|error| DownloadFailure::Failed(error.message))?;
            if !verified {
                codebot_services::fsutil::remove_file(&path).map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
                self.download(&file, &path, token, completed).await?;
            }
            completed += file.bytes;
        }
        self.set_status(Phase::Ready, Some(100), None);
        Ok(())
    }

    async fn download(&self, file: &ModelFile, path: &Path, token: &CancellationToken, completed: u64) -> Result<(), DownloadFailure> {
        let mut partial = path.as_os_str().to_owned();
        partial.push(".part");
        let partial = PathBuf::from(partial);
        let mut committed = false;
        let result = self.fetch_file(file, path, &partial, token, completed, &mut committed).await;
        if !committed {
            let _ = codebot_services::fsutil::remove_file(&partial);
        }
        result
    }

    async fn fetch_file(
        &self,
        file: &ModelFile,
        path: &Path,
        partial: &Path,
        token: &CancellationToken,
        completed: u64,
        committed: &mut bool,
    ) -> Result<(), DownloadFailure> {
        use tokio::io::AsyncWriteExt;
        codebot_services::fsutil::remove_file(partial).map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
        let url = match &self.rewrite {
            Some(rewrite) => rewrite(&file.url),
            None => file.url.clone(),
        };
        let response = stalled(token, crate::http::DOWNLOADS.get(&url).send()).await?.map_err(|error| DownloadFailure::Failed(fetch_reason(&error)))?;
        if !response.status().is_success() {
            return Err(DownloadFailure::Failed(format!("download-status-{}", response.status().as_u16())));
        }
        let mut destination = open_new_private(partial).await.map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
        let mut hash = Sha256::new();
        let mut received: u64 = 0;
        let mut last_progress: i64 = -1;
        let mut response = response;
        let read = async {
            loop {
                let chunk = stalled(token, response.chunk()).await?.map_err(|error| DownloadFailure::Failed(fetch_reason(&error)))?;
                let Some(chunk) = chunk else { break };
                received += chunk.len() as u64;
                if received > file.bytes {
                    return Err(DownloadFailure::Failed("download-too-large".to_owned()));
                }
                hash.update(&chunk);
                destination.write_all(&chunk).await.map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
                let share = (completed + received) as f64 / self.total_bytes as f64;
                let progress = (share * 100.0).floor().min(100.0) as i64;
                if progress != last_progress {
                    last_progress = progress;
                    self.set_status(Phase::Downloading, Some(progress as u32), None);
                }
            }
            Ok(())
        }
        .await;
        let _ = destination.flush().await;
        drop(destination);
        read?;
        let digest = format!("{:x}", hash.finalize());
        if received != file.bytes || digest != file.sha256 {
            return Err(DownloadFailure::Failed("download-integrity-failed".to_owned()));
        }
        std::fs::rename(partial, path).map_err(|error| DownloadFailure::Failed(io_reason(&error)))?;
        *committed = true;
        let stats = stat(path).map_err(|error| DownloadFailure::Failed(error.message))?;
        self.lock().verified.insert(file.name.clone(), stats);
        Ok(())
    }

    /// `cancel()`: stops a running download and waits for it.
    pub async fn cancel(self: &Arc<Self>) -> VoiceResult<ModelStatus> {
        let preparation = {
            let mut inner = self.lock();
            let task = inner.preparation.as_ref().map(|(_, task)| task.clone());
            if task.is_some() {
                inner.cancelled = true;
                if let Some(token) = &inner.abort {
                    token.cancel();
                }
            }
            task
        };
        let Some(preparation) = preparation else { return self.get_status().await };
        let _ = preparation.await;
        Ok(self.copy())
    }

    /// `remove(endHost)`: cancels a download, ends the host that uses the files, and removes the folder.
    pub async fn remove(self: &Arc<Self>, end_host: BoxFuture<'static, ()>) -> VoiceResult<ModelStatus> {
        let task = {
            let mut inner = self.lock();
            match &inner.removal {
                Some((_, task)) => task.clone(),
                None => {
                    inner.generation += 1;
                    let generation = inner.generation;
                    let service = Arc::clone(self);
                    let handle = tokio::spawn(async move {
                        let result = service.run_removal(end_host).await;
                        let mut inner = service.lock();
                        if inner.removal.as_ref().is_some_and(|(mine, _)| *mine == generation) {
                            inner.removal = None;
                        }
                        result
                    });
                    let task = joined(handle);
                    inner.removal = Some((generation, task.clone()));
                    task
                }
            }
        };
        task.await
    }

    async fn run_removal(self: &Arc<Self>, end_host: BoxFuture<'static, ()>) -> VoiceResult<ModelStatus> {
        if self.lock().preparation.is_some() {
            self.cancel().await?;
        }
        end_host.await;
        let directory = self.directory.clone();
        let removed = tokio::task::spawn_blocking(move || codebot_services::fsutil::remove_all(&directory))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
        if removed.is_err() {
            self.read_status().await?;
            return Err(VoiceError::text("error.voice.removeFailed"));
        }
        self.lock().verified.clear();
        self.set_status(Phase::Missing, None, None);
        Ok(self.copy())
    }

    /// `shutdown()`: stops a download and waits for running work.
    pub async fn shutdown(self: &Arc<Self>) {
        let (preparation, removal) = {
            let mut inner = self.lock();
            inner.stopping = true;
            if let Some(token) = &inner.abort {
                token.cancel();
            }
            (inner.preparation.as_ref().map(|(_, task)| task.clone()), inner.removal.as_ref().map(|(_, task)| task.clone()))
        };
        if let Some(preparation) = preparation {
            let _ = preparation.await;
        }
        if let Some(removal) = removal {
            let _ = removal.await;
        }
    }
}

fn joined(handle: tokio::task::JoinHandle<VoiceResult<ModelStatus>>) -> Shared_ {
    async move { handle.await.unwrap_or_else(|error| Err(VoiceError::new(error.to_string()))) }.boxed().shared()
}

/// A step of the download, bounded by the stall deadline and the abort token.
async fn stalled<T>(token: &CancellationToken, work: impl std::future::Future<Output = T>) -> Result<T, DownloadFailure> {
    tokio::select! {
        _ = token.cancelled() => Err(DownloadFailure::Aborted),
        outcome = tokio::time::timeout(DOWNLOAD_STALL, work) => outcome.map_err(|_| DownloadFailure::Failed("download-stalled".to_owned())),
    }
}

async fn open_new_private(path: &Path) -> std::io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path).await
}

fn stat(path: &Path) -> VoiceResult<(u64, SystemTime)> {
    let metadata = std::fs::metadata(path).map_err(|error| VoiceError::io(&error, "stat", path))?;
    Ok((metadata.len(), metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn io_reason(error: &std::io::Error) -> String {
    crate::error::errno(error).map_or_else(|| "unknown".to_owned(), |(code, _)| code.to_owned())
}

fn fetch_reason(error: &reqwest::Error) -> String {
    if error.is_timeout() { "ETIMEDOUT".to_owned() } else if error.is_connect() { "ECONNREFUSED".to_owned() } else { "unknown".to_owned() }
}

/// `downloadFailureReason(cause)` for the log: a `download-*` reason, an errno code, or `unknown`.
fn failure_reason(reason: &str) -> &str {
    let code = reason.split(':').next().unwrap_or_default();
    if reason.starts_with("download-") || (!code.is_empty() && code.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')) {
        if reason.starts_with("download-") { reason } else { code }
    } else {
        "unknown"
    }
}

/// `removeLegacyWhisperCache(directory)`.
pub fn remove_legacy_whisper_cache(directory: &Path) -> VoiceResult<()> {
    codebot_services::fsutil::remove_all(directory).map_err(|error| VoiceError::io(&error, "rm", directory))
}
