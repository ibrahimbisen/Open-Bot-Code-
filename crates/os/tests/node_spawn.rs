//! `node_spawn` on Windows with real children: this test program started again as the child (its C runtime opens
//! descriptor 3 from the table, like the app's server child does) and, when it is installed, Node itself running the
//! code of `openLocalServerControl` (src/main/local-server-child.ts). Windows only: the rules behind the table, the
//! command line and the environment are unit tests in src/node_spawn.rs that run everywhere.
#![cfg(windows)]

use codebot_os::node_spawn::{SpawnOptions, Stdio, inherited_fd, spawn};
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;

/// Set in the environment of this program when it runs as the child: `once` or `wait` (it stays after its input).
const CHILD: &str = "CODEBOT_OS_NODE_SPAWN_CHILD";
const NODE_LIKE: [Stdio; 4] = [Stdio::Ignore, Stdio::Pipe, Stdio::Pipe, Stdio::Pipe];
const WAIT: Duration = Duration::from_secs(60);

/// The child: what it got as stdin, descriptor 4, environment and arguments, a line on stderr, then each line of
/// descriptor 3 and the end of it.
#[test]
fn child_reads_descriptor_3() {
    let Some(mode) = std::env::var_os(CHILD) else { return };
    let mut out = std::io::stdout().lock();
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    writeln!(out, "child:stdin:{}", input.len()).unwrap();
    writeln!(out, "child:fd4:{}", inherited_fd(4).is_some()).unwrap();
    let value = std::env::var("CODEBOT_OS_VALUE").unwrap_or_default();
    writeln!(out, "child:env:{value}:{}", std::env::var_os("SYSTEMROOT").is_some()).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    writeln!(out, "child:args:{}", serde_json::to_string(&args).unwrap()).unwrap();
    out.flush().unwrap();
    eprintln!("child:stderr");
    let control = inherited_fd(3).expect("descriptor 3 is open");
    for line in BufReader::new(control).lines() {
        writeln!(out, "child:fd3:{}", line.unwrap()).unwrap();
        out.flush().unwrap();
    }
    writeln!(out, "child:end").unwrap();
    out.flush().unwrap();
    if mode == "wait" {
        loop {
            std::thread::sleep(WAIT);
        }
    }
}

/// libtest arguments that run only the child test of this program.
fn only_the_child() -> Vec<String> {
    ["child_reads_descriptor_3", "--exact", "--nocapture", "--test-threads=1"].map(String::from).to_vec()
}

fn child(mode: &str, extra: &[&str]) -> SpawnOptions {
    let mut args = only_the_child();
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    SpawnOptions {
        program: std::env::current_exe().unwrap().to_string_lossy().into_owned(),
        args,
        // No SYSTEMROOT or PATH: they come from this process, like with libuv.
        env: vec![(CHILD.into(), mode.into()), ("CODEBOT_OS_VALUE".into(), "a b=c".into())],
        cwd: None,
        stdio: NODE_LIKE.to_vec(),
        hide_windows: true,
    }
}

/// The lines of `pipe` that have `marker`, from the marker on (libtest may write before it on the same line).
async fn marked_lines(pipe: NamedPipeServer, marker: &str) -> Vec<String> {
    let mut lines = tokio::io::BufReader::new(pipe).lines();
    let mut seen = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        if let Some((_, rest)) = line.split_once(marker) {
            seen.push(rest.to_owned());
        }
    }
    seen
}

#[tokio::test]
async fn the_child_reads_its_control_lines_from_descriptor_3() {
    let extra = ["two words", r#"say "hi""#, r"trailing\", r"C:\Program Files\CodeBot\", ""];
    let mut child = spawn(&child("once", &extra)).await.unwrap();
    assert!(child.id() > 0);
    assert!(child.take_pipe(0).is_none(), "descriptor 0 is NUL");
    let mut control = child.take_pipe(3).unwrap();
    let output = tokio::spawn(marked_lines(child.take_pipe(1).unwrap(), "child:"));
    let mut stderr = child.take_pipe(2).unwrap();
    control.write_all(b"first\n{\"type\":\"publish\"}\n").await.unwrap();
    drop(control);
    let mut errors = String::new();
    tokio::time::timeout(WAIT, stderr.read_to_string(&mut errors)).await.unwrap().unwrap();
    let seen = tokio::time::timeout(WAIT, output).await.unwrap().unwrap();
    assert_eq!(child.wait().await.unwrap(), 0, "{seen:?}");
    let mut args = only_the_child();
    args.extend(extra.map(String::from));
    let args = format!("args:{}", serde_json::to_string(&args).unwrap());
    assert_eq!(
        seen,
        ["stdin:0", "fd4:false", "env:a b=c:true", args.as_str(), "fd3:first", r#"fd3:{"type":"publish"}"#, "end"]
    );
    assert!(errors.contains("child:stderr"), "{errors}");
}

#[tokio::test]
async fn terminate_ends_the_child_like_node_kill() {
    let mut child = spawn(&child("wait", &[])).await.unwrap();
    let mut output = tokio::io::BufReader::new(child.take_pipe(1).unwrap()).lines();
    drop(child.take_pipe(3));
    loop {
        let line = tokio::time::timeout(WAIT, output.next_line()).await.unwrap().unwrap().expect("the child's end line");
        if line.contains("child:end") {
            break;
        }
    }
    assert!(child.terminate().unwrap());
    assert_eq!(child.wait().await.unwrap(), 1, "TerminateProcess with 1, like Node's kill");
    assert!(!child.terminate().unwrap(), "ended already: Node's ESRCH");
    assert_eq!(child.wait().await.unwrap(), 1);
    let rest = tokio::time::timeout(WAIT, output.next_line()).await.unwrap().unwrap();
    assert_eq!(rest, None, "the output ends with the process");
}

#[tokio::test]
async fn dropping_the_child_ends_it() {
    let mut child = spawn(&child("wait", &[])).await.unwrap();
    let mut output = child.take_pipe(1).unwrap();
    let _control = child.take_pipe(3);
    drop(child);
    let mut everything = Vec::new();
    tokio::time::timeout(WAIT, output.read_to_end(&mut everything)).await.unwrap().unwrap();
}

#[tokio::test]
async fn refuses_what_node_refuses() {
    let missing = SpawnOptions { program: r"C:\no\such\program.exe".into(), ..child("once", &[]) };
    assert_eq!(spawn(&missing).await.err().unwrap().kind(), std::io::ErrorKind::NotFound);
    let bare = SpawnOptions { program: "cmd.exe".into(), ..child("once", &[]) };
    assert_eq!(spawn(&bare).await.err().unwrap().kind(), std::io::ErrorKind::InvalidInput);
}

fn node() -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join("node.exe")).find(|path| path.is_file())
}

#[tokio::test]
async fn node_reads_descriptor_3_like_the_server_child() {
    let Some(node) = node() else {
        eprintln!("node.exe is not on PATH: the Node child is not tested here");
        return;
    };
    // `openLocalServerControl` on Windows, and the `end` handler of src/main/index.ts.
    let script = r#"
const { Socket } = require("node:net");
const control = new Socket({ fd: 3, readable: true, writable: false });
require("node:readline").createInterface({ input: control }).on("line", (line) => process.stdout.write(`node:${line}\n`));
control.once("end", () => process.stdout.write("node:end\n"));
"#;
    let env = std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?))).collect();
    let options = SpawnOptions {
        program: node.to_string_lossy().into_owned(),
        args: vec!["-e".into(), script.into()],
        env,
        cwd: None,
        stdio: NODE_LIKE.to_vec(),
        hide_windows: true,
    };
    let mut child = spawn(&options).await.unwrap();
    let mut control = child.take_pipe(3).unwrap();
    let output = tokio::spawn(marked_lines(child.take_pipe(1).unwrap(), "node:"));
    control.write_all(b"{\"type\":\"publish\",\"machineToken\":\"t\"}\nsecond\n").await.unwrap();
    drop(control);
    let seen = tokio::time::timeout(WAIT, output).await.unwrap().unwrap();
    assert_eq!(seen, [r#"{"type":"publish","machineToken":"t"}"#, "second", "end"]);
    assert_eq!(child.wait().await.unwrap(), 0);
}
