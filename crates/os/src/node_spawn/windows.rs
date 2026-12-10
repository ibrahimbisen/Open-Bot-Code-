//! The Windows part of `node_spawn`: the pipes, the `NUL` descriptors, `CreateProcessW` with the CRT descriptor
//! table, the job object, the end of the process, and the child's side (`inherited_fd`).
//!
//! Plain `extern "system"` declarations like crates/os/src/windows.rs, no extra dependency. Each `unsafe` block has
//! a SAFETY note. The parent ends of the pipes are tokio named pipes (safe API, overlapped, on the runtime's IOCP);
//! the child ends are opened with `std::fs::OpenOptions`.
#![allow(unsafe_code)]

use super::{Prepared, SpawnOptions, Stdio, crt_flags, crt_handle_table, prepare};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
use tokio::sync::oneshot;

type Handle = *mut c_void;

/// `SECURITY_ATTRIBUTES`.
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    security_descriptor: *mut c_void,
    inherit_handle: i32,
}

/// `STARTUPINFOW`, field for field.
#[repr(C)]
struct StartupInfo {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_count_chars: u32,
    y_count_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    reserved2_size: u16,
    reserved2: *mut u8,
    std_input: Handle,
    std_output: Handle,
    std_error: Handle,
}

/// `STARTUPINFOEXW`.
#[repr(C)]
struct StartupInfoEx {
    startup_info: StartupInfo,
    attribute_list: *mut c_void,
}

/// `PROCESS_INFORMATION`.
#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    process_id: u32,
    thread_id: u32,
}

/// `JOBOBJECT_BASIC_LIMIT_INFORMATION` (the two `LARGE_INTEGER`s as `i64`).
#[repr(C)]
struct BasicLimits {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

/// `IO_COUNTERS`.
#[repr(C)]
struct IoCounters {
    read_operations: u64,
    write_operations: u64,
    other_operations: u64,
    read_bytes: u64,
    write_bytes: u64,
    other_bytes: u64,
}

/// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
#[repr(C)]
struct ExtendedLimits {
    basic: BasicLimits,
    io: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

// The sizes of the Windows SDK headers on 64-bit Windows (x64 and ARM64).
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SecurityAttributes>() == 24);
    assert!(size_of::<StartupInfo>() == 104);
    assert!(size_of::<StartupInfoEx>() == 112);
    assert!(size_of::<ProcessInformation>() == 24);
    assert!(size_of::<ExtendedLimits>() == 144);
};

const STARTF_USESHOWWINDOW: u32 = 0x0000_0001;
const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
const SW_HIDE: u16 = 0;
const SW_SHOWDEFAULT: u16 = 10;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const FILE_GENERIC_READ: u32 = 0x0012_0089;
const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const INVALID_HANDLE_VALUE: usize = usize::MAX;
const INFINITE: u32 = u32::MAX;
const WAIT_OBJECT_0: u32 = 0;
const STILL_ACTIVE: u32 = 259;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_PIPE_BUSY: i32 = 231;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
const JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION: u32 = 0x0000_0400;
const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
const JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
/// The buffers of libuv's pipes (`uv__pipe_server`).
const PIPE_BUFFER: u32 = 65_536;
/// Pipe names to try when one is taken (libuv tries the next one until one is free).
const NAME_ATTEMPTS: u32 = 16;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateProcessW(
        application_name: *const u16,
        command_line: *mut u16,
        process_attributes: *const SecurityAttributes,
        thread_attributes: *const SecurityAttributes,
        inherit_handles: i32,
        creation_flags: u32,
        environment: *const c_void,
        current_directory: *const u16,
        startup_info: *const StartupInfo,
        process_information: *mut ProcessInformation,
    ) -> i32;
    fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: u32,
        attribute: usize,
        value: *const c_void,
        size: usize,
        previous_value: *mut c_void,
        return_size: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
    fn GetExitCodeProcess(process: Handle, exit_code: *mut u32) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn CreateJobObjectW(attributes: *const SecurityAttributes, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, information: *const c_void, length: u32) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
}

/// `_invalid_parameter_handler` of the C runtime.
type InvalidParameterHandler = unsafe extern "C" fn(*const u16, *const u16, *const u16, u32, usize);

// The C runtime (UCRT) that every Rust program on Windows links.
unsafe extern "C" {
    fn _get_osfhandle(fd: i32) -> isize;
    fn _set_thread_local_invalid_parameter_handler(handler: Option<InvalidParameterHandler>) -> Option<InvalidParameterHandler>;
}

/// Lets `_get_osfhandle` return -1 for a descriptor that is not open instead of ending the process (libuv installs
/// the same kind of handler).
unsafe extern "C" fn ignore_invalid_parameter(_: *const u16, _: *const u16, _: *const u16, _: u32, _: usize) {}

/// A child started by [`spawn`]. Dropping it ends the process if it still runs (like tokio's `kill_on_drop`).
pub struct Child {
    pid: u32,
    process: Arc<OwnedHandle>,
    pipes: Vec<Option<NamedPipeServer>>,
    exit: Option<oneshot::Receiver<io::Result<u32>>>,
    code: Option<u32>,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// The parent's end of the pipe of descriptor `fd` (a `Stdio::Pipe`), once.
    pub fn take_pipe(&mut self, fd: usize) -> Option<NamedPipeServer> {
        self.pipes.get_mut(fd)?.take()
    }

    /// Ends the process the way Node's `kill` does on Windows for SIGTERM and SIGKILL (libuv `uv__kill`):
    /// `TerminateProcess` with exit code 1. `Ok(false)` when it had ended already (Node's `ESRCH`).
    pub fn terminate(&self) -> io::Result<bool> {
        terminate(self.process.as_raw_handle())
    }

    /// Waits for the end of the process and gives its exit code (the `DWORD` of `GetExitCodeProcess`). Cancel-safe.
    pub async fn wait(&mut self) -> io::Result<u32> {
        if let Some(code) = self.code {
            return Ok(code);
        }
        let Some(exit) = self.exit.as_mut() else {
            return Err(io::Error::other("The end of this process cannot be read."));
        };
        let result = exit.await;
        self.exit = None;
        let code = result.map_err(|_| io::Error::other("The end of this process cannot be read."))??;
        self.code = Some(code);
        Ok(code)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.code.is_none() {
            let _ = self.terminate();
        }
    }
}

fn terminate(process: RawHandle) -> io::Result<bool> {
    // SAFETY: `process` is the open handle of a process that this module started (all access rights).
    if unsafe { TerminateProcess(process, 1) } != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_ACCESS_DENIED) {
        let mut code = 0u32;
        // SAFETY: as above; `code` is a valid output slot.
        if unsafe { GetExitCodeProcess(process, &mut code) } != 0 && code != STILL_ACTIVE {
            return Ok(false);
        }
        // SAFETY: as above.
        if unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0 {
            return Ok(false);
        }
    }
    Err(error)
}

fn wait_for_exit(process: &OwnedHandle) -> io::Result<u32> {
    // SAFETY: an open process handle with SYNCHRONIZE access, alive for the whole call.
    if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0u32;
    // SAFETY: as above; `code` is a valid output slot.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(code)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `GetFileAttributesW` finds something that is not a folder (libuv `search_path_join_test`).
fn is_file(path: &[u16]) -> bool {
    // SAFETY: `path` is NUL-terminated and lives across the call.
    let attributes = unsafe { GetFileAttributesW(path.as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY == 0
}

/// The `NUL` device for an ignored descriptor 0 (read) or 1 and 2 (write), like libuv's `uv__create_nul_handle`.
fn nul(fd: usize) -> io::Result<OwnedHandle> {
    let access = if fd == 0 { FILE_GENERIC_READ } else { FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES };
    let file = OpenOptions::new().access_mode(access).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(r"\\.\NUL")?;
    Ok(file.into())
}

/// A connected pipe like libuv's `uv__create_stdio_pipe_pair` for a Node `"pipe"`: the parent's end is the server of a
/// new named pipe (duplex, overlapped, byte mode, one instance, `WRITE_DAC`); the child's end is a synchronous client
/// with `GENERIC_READ | GENERIC_WRITE | WRITE_DAC`, not shared.
async fn pipe_pair() -> io::Result<(NamedPipeServer, OwnedHandle)> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let name = format!(r"\\.\pipe\codebot-{}-{:016x}", std::process::id(), rand::random::<u64>());
        let created = ServerOptions::new()
            .access_inbound(true)
            .access_outbound(true)
            .first_pipe_instance(true)
            .write_dac(true)
            .reject_remote_clients(true)
            .pipe_mode(PipeMode::Byte)
            .max_instances(1)
            .in_buffer_size(PIPE_BUFFER)
            .out_buffer_size(PIPE_BUFFER)
            .create(&name);
        let server = match created {
            Ok(server) => server,
            // The name is taken: try another one.
            Err(error) if attempt < NAME_ATTEMPTS && matches!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY)) => continue,
            Err(error) => return Err(error),
        };
        let client = OpenOptions::new().access_mode(GENERIC_READ | GENERIC_WRITE | WRITE_DAC).share_mode(0).open(&name)?;
        // The client is connected already: this returns at once, and the pipe starts reading and can be written.
        server.connect().await?;
        return Ok((server, client.into()));
    }
}

/// A `PROC_THREAD_ATTRIBUTE_LIST` with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`: the child inherits these handles and no
/// other inheritable handle of this process. The handles stay borrowed as long as the list (Windows keeps the pointer).
struct HandleList<'a> {
    _buffer: Vec<usize>,
    list: *mut c_void,
    handles: PhantomData<&'a [RawHandle]>,
}

impl<'a> HandleList<'a> {
    fn new(handles: &'a [RawHandle]) -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: a null list with a valid size slot only asks for the size (the call fails on purpose).
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: *mut c_void = buffer.as_mut_ptr().cast();
        // SAFETY: `list` points to at least `size` writable, pointer-aligned bytes that live (unmoved: the Vec is never
        // resized) as long as `self`.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // From here on `Drop` deletes the list.
        let this = Self { _buffer: buffer, list, handles: PhantomData };
        // SAFETY: the list is initialized; `handles` is borrowed for `'a`, so it stays alive and unmoved until the
        // list is deleted.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                this.list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null_mut(),
            )
        };
        if updated == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(this)
    }
}

impl Drop for HandleList<'_> {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `new` and is deleted once.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

/// Makes handles inheritable for as long as it lives (only `CreateProcessW` needs them so).
struct Inheritable<'a>(&'a [RawHandle]);

impl<'a> Inheritable<'a> {
    fn new(handles: &'a [RawHandle]) -> io::Result<Self> {
        for (index, &handle) in handles.iter().enumerate() {
            // SAFETY: an open handle that the caller owns for `'a`.
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
                let error = io::Error::last_os_error();
                drop(Self(&handles[..index]));
                return Err(error);
            }
        }
        Ok(Self(handles))
    }
}

impl Drop for Inheritable<'_> {
    fn drop(&mut self) {
        for &handle in self.0 {
            // SAFETY: as in `new`. A child has its copies already; this keeps the children that this process starts
            // later (in any thread) from inheriting the handle before it is closed.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// The job object of this process for its children, made once (libuv `uv__init_global_job_handle`): a child in it
/// ends when this process ends (`KILL_ON_JOB_CLOSE`: only this process holds the handle), its own children are not
/// in it (`SILENT_BREAKAWAY_OK`), it may leave it (`BREAKAWAY_OK`) and a crash ends it without an error dialog
/// (`DIE_ON_UNHANDLED_EXCEPTION`). `None` when Windows refuses the job (libuv stops the whole process then; here
/// the children run without it).
fn job() -> Option<RawHandle> {
    static JOB: OnceLock<Option<OwnedHandle>> = OnceLock::new();
    JOB.get_or_init(|| {
        // SAFETY: no attributes (the handle is not inheritable) and no name.
        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: a new handle that nothing else owns.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let limits = ExtendedLimits {
            basic: BasicLimits {
                per_process_user_time_limit: 0,
                per_job_user_time_limit: 0,
                limit_flags: JOB_OBJECT_LIMIT_BREAKAWAY_OK
                    | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK
                    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                minimum_working_set_size: 0,
                maximum_working_set_size: 0,
                active_process_limit: 0,
                affinity: 0,
                priority_class: 0,
                scheduling_class: 0,
            },
            io: IoCounters { read_operations: 0, write_operations: 0, other_operations: 0, read_bytes: 0, write_bytes: 0, other_bytes: 0 },
            process_memory_limit: 0,
            job_memory_limit: 0,
            peak_process_memory_used: 0,
            peak_job_memory_used: 0,
        };
        let length = u32::try_from(size_of::<ExtendedLimits>()).ok()?;
        // SAFETY: `limits` is a JOBOBJECT_EXTENDED_LIMIT_INFORMATION of `length` bytes that lives across the call.
        let set = unsafe {
            SetInformationJobObject(job.as_raw_handle(), JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&raw const limits).cast(), length)
        };
        (set != 0).then_some(job)
    })
    .as_ref()
    .map(AsRawHandle::as_raw_handle)
}

/// Starts `options.program` with the descriptors of `options.stdio` passed like Node passes its `stdio` on Windows
/// (see the module documentation of `node_spawn`). Fails with `NotFound` when no program file exists, like Node's
/// `ENOENT`. Needs a tokio runtime with IO (the parent's pipe ends are on its IOCP).
pub async fn spawn(options: &SpawnOptions) -> io::Result<Child> {
    let prepared = prepare(options, |name| std::env::var_os(name).map(|value| value.encode_wide().collect()))?;
    let Some(program) = prepared.programs.iter().map(|path| wide(path)).find(|path| is_file(path)) else {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("The program {} does not exist.", options.program)));
    };
    let mut ends: Vec<Option<OwnedHandle>> = Vec::with_capacity(prepared.stdio.len());
    let mut pipes = Vec::with_capacity(prepared.stdio.len());
    for (fd, stdio) in prepared.stdio.iter().enumerate() {
        let (end, pipe) = match stdio {
            Stdio::Pipe => {
                let (server, client) = pipe_pair().await?;
                (Some(client), Some(server))
            }
            Stdio::Ignore if fd <= 2 => (Some(nul(fd)?), None),
            Stdio::Ignore => (None, None),
        };
        ends.push(end);
        pipes.push(pipe);
    }
    let (process, pid) = create_process(&program, prepared, &ends, options.hide_windows)?;
    // The child has its own copies now. Ours must go, or the pipes would not end when the child ends.
    drop(ends);
    if let Some(job) = job() {
        // SAFETY: both handles are open. Windows refuses (ERROR_ACCESS_DENIED) when this process is in a job that
        // does not allow it; libuv goes on without the job then, and so does this.
        unsafe { AssignProcessToJobObject(job, process.as_raw_handle()) };
    }
    let process = Arc::new(process);
    let mut child = Child { pid, process: process.clone(), pipes, exit: None, code: None };
    let (sender, receiver) = oneshot::channel();
    // Dropping `child` on an error ends the process.
    std::thread::Builder::new().name("codebot-child-exit".into()).spawn(move || {
        let _ = sender.send(wait_for_exit(&process));
    })?;
    child.exit = Some(receiver);
    Ok(child)
}

/// `CreateProcessW` like libuv's `uv_spawn`, with the handles in `ends` (by descriptor) as the CRT table and the
/// standard handles. They are inheritable only during the call.
fn create_process(program: &[u16], mut prepared: Prepared, ends: &[Option<OwnedHandle>], hide: bool) -> io::Result<(OwnedHandle, u32)> {
    let raw = |fd: usize| ends.get(fd).and_then(Option::as_ref).map(AsRawHandle::as_raw_handle);
    let fds: Vec<(u8, usize)> = prepared
        .stdio
        .iter()
        .enumerate()
        .map(|(fd, stdio)| (crt_flags(fd, *stdio), raw(fd).map_or(INVALID_HANDLE_VALUE, |handle| handle.addr())))
        .collect();
    let mut table = crt_handle_table(&fds);
    let table_size = u16::try_from(table.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let inherited: Vec<RawHandle> = ends.iter().flatten().map(AsRawHandle::as_raw_handle).collect();
    let standard = |fd: usize| raw(fd).unwrap_or(std::ptr::without_provenance_mut(INVALID_HANDLE_VALUE));

    let inheritable = Inheritable::new(&inherited)?;
    let list = HandleList::new(&inherited)?;
    let startup = StartupInfoEx {
        startup_info: StartupInfo {
            cb: size_of::<StartupInfoEx>() as u32,
            reserved: null_mut(),
            desktop: null_mut(),
            title: null_mut(),
            x: 0,
            y: 0,
            x_size: 0,
            y_size: 0,
            x_count_chars: 0,
            y_count_chars: 0,
            fill_attribute: 0,
            flags: STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW,
            show_window: if hide { SW_HIDE } else { SW_SHOWDEFAULT },
            reserved2_size: table_size,
            reserved2: table.as_mut_ptr(),
            std_input: standard(0),
            std_output: standard(1),
            std_error: standard(2),
        },
        attribute_list: list.list,
    };
    let mut flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    if hide {
        flags |= CREATE_NO_WINDOW;
    }
    let mut information = ProcessInformation { process: null_mut(), thread: null_mut(), process_id: 0, thread_id: 0 };
    let cwd = prepared.cwd.as_ref().map_or(null(), |cwd| cwd.as_ptr());
    // SAFETY: `program`, the command line, the environment block and `cwd` are NUL-terminated UTF-16 that live across
    // the call (the command line is writable, as CreateProcessW wants); `startup` is a STARTUPINFOEXW whose table,
    // handles and attribute list outlive the call; `information` is a valid output slot.
    let created = unsafe {
        CreateProcessW(
            program.as_ptr(),
            prepared.command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            prepared.environment.as_ptr().cast(),
            cwd,
            (&raw const startup).cast(),
            &mut information,
        )
    };
    let error = (created == 0).then(io::Error::last_os_error);
    drop(list);
    drop(inheritable);
    if let Some(error) = error {
        return Err(error);
    }
    // SAFETY: CreateProcessW succeeded, so both handles are new and owned by this function.
    let (process, thread) = unsafe { (OwnedHandle::from_raw_handle(information.process), OwnedHandle::from_raw_handle(information.thread)) };
    drop(thread);
    Ok((process, information.process_id))
}

/// The child's side: the handle that the parent passed as descriptor `fd` through the CRT table (this module, Node or
/// libuv), as what the C runtime gives `_get_osfhandle(fd)`, duplicated into an owned `File` (the descriptor stays
/// open). `None` when the descriptor is not open. The server child of the app reads descriptor 3 like that.
pub fn inherited_fd(fd: i32) -> Option<File> {
    // SAFETY: sets this thread's handler for invalid parameters; the previous one is put back below.
    let previous = unsafe { _set_thread_local_invalid_parameter_handler(Some(ignore_invalid_parameter)) };
    // SAFETY: `_get_osfhandle` only reads the descriptor table; with the handler above a descriptor that is not open
    // gives -1 instead of ending the process.
    let raw = unsafe { _get_osfhandle(fd) };
    // SAFETY: as above.
    unsafe { _set_thread_local_invalid_parameter_handler(previous) };
    // -1 is not open, -2 is a standard descriptor without a console.
    if raw == -1 || raw == -2 {
        return None;
    }
    // SAFETY: the C runtime keeps the handle of an open descriptor until the descriptor is closed, which nothing does
    // while it is borrowed here for the duplication.
    let handle = unsafe { BorrowedHandle::borrow_raw(std::ptr::without_provenance_mut(raw as usize)) };
    handle.try_clone_to_owned().ok().map(File::from)
}
