//! The child's two pipes to the desktop app: the control input (`openLocalServerControl`: stdin, or descriptor 3 on
//! Windows, where stdin is `NUL`) and the line output (stdout).
//!
//! Both run on their own threads with plain blocking I/O, so neither a full pipe nor a read that never returns can hold
//! the runtime (or its shutdown). The end of the control input, or a read error, is the desktop app's stop request
//! (Electron: `localServerControl.once("end" | "error", quitAfterSignal)`).
use crate::lines::LineSplitter;
use std::io::{Read, Write};
use tokio_util::sync::CancellationToken;

/// Opens the control input: stdin on macOS and Linux, descriptor 3 on Windows (`new Socket({ fd: 3 })`). Err when
/// Windows gave this process no descriptor 3.
pub fn open_control() -> std::io::Result<Box<dyn Read + Send>> {
    #[cfg(windows)]
    {
        match codebot_os::node_spawn::inherited_fd(crate::protocol::CONTROL_FD) {
            Some(file) => Ok(Box::new(file)),
            None => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "descriptor 3 is not open")),
        }
    }
    #[cfg(not(windows))]
    {
        Ok(Box::new(std::io::stdin()))
    }
}

/// Reads the control input on its own thread: each line goes to `on_line` (with the last line at the end of the
/// input), then `stop` is cancelled at the end or at a read error.
pub fn read_control(
    mut input: Box<dyn Read + Send>,
    on_line: impl Fn(String) + Send + 'static,
    stop: CancellationToken,
) -> std::io::Result<()> {
    std::thread::Builder::new().name("local-server-control".into()).spawn(move || {
        let mut splitter = LineSplitter::default();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match input.read(&mut buffer) {
                Ok(0) => {
                    if let Some(line) = splitter.finish() {
                        on_line(line);
                    }
                    break;
                }
                Ok(read) => splitter.push(&buffer[..read]).into_iter().for_each(&on_line),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    tracing::debug!(%error, "The control pipe of the desktop app failed.");
                    break;
                }
            }
        }
        stop.cancel();
    })?;
    Ok(())
}

/// What the output thread gets.
enum Item {
    Line(String),
    /// Answered once every line before it is written.
    Flush(std::sync::mpsc::Sender<()>),
}

/// The line output: lines are written whole and in order by one thread (`process.stdout.write`); a closed output is
/// ignored.
#[derive(Clone)]
pub struct Output(std::sync::mpsc::Sender<Item>);

impl Output {
    /// The output to `writer` (stdout in the child).
    pub fn new(mut writer: impl Write + Send + 'static) -> std::io::Result<Self> {
        let (sender, receiver) = std::sync::mpsc::channel::<Item>();
        std::thread::Builder::new().name("local-server-output".into()).spawn(move || {
            for item in receiver {
                match item {
                    Item::Line(line) => {
                        let _ = writer.write_all(line.as_bytes()).and_then(|()| writer.flush());
                    }
                    Item::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        })?;
        Ok(Self(sender))
    }

    /// The child's stdout.
    pub fn stdout() -> std::io::Result<Self> {
        Self::new(std::io::stdout())
    }

    pub fn write(&self, line: String) {
        let _ = self.0.send(Item::Line(line));
    }

    /// Waits at most `deadline` until the lines written before are out (before the process ends).
    pub fn flush(&self, deadline: std::time::Duration) {
        let (done, flushed) = std::sync::mpsc::channel();
        if self.0.send(Item::Flush(done)).is_ok() {
            let _ = flushed.recv_timeout(deadline);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn the_control_reader_gives_every_line_then_stops() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let stop = CancellationToken::new();
        let input = std::io::Cursor::new(b"{\"type\":\"unpublish\"}\r\nlast".to_vec());
        read_control(Box::new(input), move |line| sink.lock().unwrap().push(line), stop.clone()).unwrap();
        for _ in 0..200 {
            if stop.is_cancelled() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(stop.is_cancelled());
        assert_eq!(*lines.lock().unwrap(), ["{\"type\":\"unpublish\"}", "last"]);
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_output_keeps_the_order() {
        let shared = Shared::default();
        let output = Output::new(shared.clone()).unwrap();
        for index in 0..100 {
            output.write(format!("line {index}\n"));
        }
        let expected: String = (0..100).map(|index| format!("line {index}\n")).collect();
        output.flush(Duration::from_secs(5));
        assert_eq!(String::from_utf8(shared.0.lock().unwrap().clone()).unwrap(), expected);
    }
}
