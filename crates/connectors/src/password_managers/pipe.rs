use crate::effects::Pending;
use crate::error::ConnError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub type Answer = Arc<dyn Fn(String) -> Pending<Result<(), ConnError>> + Send + Sync>;
pub type OnRead = Arc<dyn Fn(Answer) + Send + Sync>;

const POLL_MS: u64 = 500;

pub struct ExtraPasswordPipe {
    pub path: PathBuf,
    closed: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl ExtraPasswordPipe {
    pub async fn close(self) {
        self.closed.cancel();
        let _ = self.task.await;
    }
}

#[cfg(unix)]
type Writer = Arc<tokio::sync::Mutex<Option<std::fs::File>>>;

#[cfg(unix)]
pub async fn open_extra_password_pipe(directory: &Path, on_read: OnRead) -> Result<ExtraPasswordPipe, ConnError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = directory.join("extra-password");
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::from_bits_truncate(0o600)).map_err(|errno| ConnError::new(format!("mkfifo: {}: {}", path.display(), errno.desc())))?;
    let closed = CancellationToken::new();
    let token = closed.clone();
    let fifo = path.clone();
    let task = tokio::spawn(async move {
        let mut armed = true;
        let mut current: Option<Writer> = None;
        loop {
            tokio::select! {
                () = token.cancelled() => break,
                () = tokio::time::sleep(std::time::Duration::from_millis(POLL_MS)) => {}
            }
            let opened = std::fs::OpenOptions::new().write(true).custom_flags(nix::libc::O_NONBLOCK).open(&fifo);
            let Ok(file) = opened else {
                armed = true;
                continue;
            };
            if !armed {
                drop(file);
                continue;
            }
            armed = false;
            let writer: Writer = Arc::new(tokio::sync::Mutex::new(Some(file)));
            current = Some(Arc::clone(&writer));
            let (sender, written) = tokio::sync::oneshot::channel::<()>();
            let sender = Arc::new(std::sync::Mutex::new(Some(sender)));
            let answer: Answer = Arc::new(move |password: String| {
                let (writer, sender) = (Arc::clone(&writer), Arc::clone(&sender));
                Box::pin(async move {
                    let Some(mut file) = writer.lock().await.take() else {
                        return Ok(());
                    };
                    let outcome = tokio::task::spawn_blocking(move || {
                        let outcome = file.write_all(password.as_bytes());
                        drop(file);
                        outcome
                    })
                    .await
                    .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
                    if let Some(sender) = sender.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                        let _ = sender.send(());
                    }
                    outcome.map_err(|error| ConnError::io(&error, "write", None))
                })
            });
            on_read(answer);
            tokio::select! {
                () = token.cancelled() => break,
                _ = written => {}
            }
        }
        if let Some(writer) = current {
            drop(writer.lock().await.take());
        }
    });
    Ok(ExtraPasswordPipe { path, closed, task })
}

#[cfg(windows)]
pub async fn open_extra_password_pipe(_directory: &Path, on_read: OnRead) -> Result<ExtraPasswordPipe, ConnError> {
    use tokio::io::AsyncWriteExt;
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = format!(r"\\.\pipe\codebot-protonpass-{}", crate::installer::random_hex(12));
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).map_err(|error| ConnError::new(error.to_string()))?;
    let closed = CancellationToken::new();
    let token = closed.clone();
    let pipe_name = name.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                () = token.cancelled() => return,
                connected = server.connect() => if connected.is_err() { return; },
            }
            let next = match ServerOptions::new().create(&pipe_name) {
                Ok(next) => next,
                Err(_) => return,
            };
            let connection = std::mem::replace(&mut server, next);
            let slot = Arc::new(tokio::sync::Mutex::new(Some(connection)));
            let answer: Answer = Arc::new(move |password: String| {
                let slot = Arc::clone(&slot);
                Box::pin(async move {
                    if let Some(mut connection) = slot.lock().await.take() {
                        let _ = connection.write_all(password.as_bytes()).await;
                        let _ = connection.flush().await;
                        let _ = connection.disconnect();
                    }
                    Ok(())
                })
            });
            on_read(answer);
        }
    });
    Ok(ExtraPasswordPipe { path: PathBuf::from(name), closed, task })
}
