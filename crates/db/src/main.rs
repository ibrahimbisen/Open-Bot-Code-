use codebot_db::{Host, READY_LINE, handle_line};
use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if writeln!(out, "{READY_LINE}")
        .and_then(|()| out.flush())
        .is_err()
    {
        return;
    }
    let mut host = Host::new();
    let mut input = stdin.lock();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match input.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buffer);
        if let Some(response) = handle_line(&mut host, &line)
            && writeln!(out, "{response}")
                .and_then(|()| out.flush())
                .is_err()
        {
            break;
        }
    }
}
