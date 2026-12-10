//! Child programs without a console window on Windows: Node's `spawn(..., { windowsHide: true })`.
//!
//! The app is a GUI program on Windows. A console program that it starts (an MCP server, a CLI, `taskkill`) gets a
//! console window of its own unless the start asks for none. Node's `windowsHide: true` asks libuv for
//! `CREATE_NO_WINDOW` (plus a hidden first window for GUI programs); the Rust ports call [`hide_console`] where the
//! TypeScript code passes `windowsHide: true`. Other systems: nothing changes.
use std::process::Command;

/// `CREATE_NO_WINDOW` (`winbase.h`): the console program runs without a console window.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `windowsHide: true` for a `std::process::Command`. For a `tokio::process::Command` pass `command.as_std_mut()`.
pub fn hide_console(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_still_runs() {
        let program = if cfg!(windows) { "cmd" } else { "true" };
        let mut command = Command::new(program);
        if cfg!(windows) {
            command.args(["/C", "exit", "0"]);
        }
        let status = hide_console(&mut command).status().expect("start");
        assert!(status.success());
    }
}
