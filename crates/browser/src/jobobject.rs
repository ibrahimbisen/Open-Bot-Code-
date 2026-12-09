//! Windows: the browser runs inside a Job Object with `KILL_ON_JOB_CLOSE`, so every process Chrome starts dies with it,
//! also when this host crashes (the system closes the job handle). On other systems `Tree` is an empty marker and the
//! kill goes through the process group (see `launch::kill_plan`).
//!
//! The Windows part could not be run where it was written (macOS); it follows the documented calls
//! (`CreateJobObjectW`, `SetInformationJobObject`, `AssignProcessToJobObject`, `TerminateJobObject`) and keeps
//! `taskkill /T /F` as the second step of every kill. A process Chrome started in the moment between its start and the
//! assignment is not in the job; `taskkill /T` reaches it while its parent is still alive.
#![allow(unsafe_code)]

use tokio::process::Child;

/// Handle to the job of one browser. Dropping it closes the job (which kills what is still running in it on Windows).
#[derive(Default)]
pub struct Tree {
    #[cfg(windows)]
    job: Option<win::Job>,
}

impl Tree {
    /// Put the just started `child` into a new job. Never fails: without a job the kill uses `taskkill` only.
    pub fn attach(child: &Child) -> Tree {
        #[cfg(windows)]
        {
            Tree {
                job: child
                    .raw_handle()
                    .and_then(|h| win::Job::with_process(h).ok()),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Tree::default()
        }
    }

    pub fn has_job(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// End every process of the job at once. `false` when there is no job (or the call failed).
    pub fn terminate(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.as_ref().is_some_and(win::Job::terminate)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

#[cfg(windows)]
mod win {
    use std::{ffi::c_void, mem, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
    };

    pub struct Job(HANDLE);

    // The handle is only used through `&self` calls that the system serializes.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn with_process(process: HANDLE) -> Result<Job, std::io::Error> {
            // SAFETY: plain calls into the Win32 job API with a null name/attributes, a zeroed limit structure of the
            // size the call expects, and a process handle that the caller owns for the whole call.
            unsafe {
                let handle = CreateJobObjectW(ptr::null(), ptr::null());
                if handle.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Job(handle); // closes the handle on every early return below
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    ptr::from_ref(&info).cast::<c_void>(),
                    mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set == 0 || AssignProcessToJobObject(job.0, process) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(job)
            }
        }

        pub fn terminate(&self) -> bool {
            // SAFETY: `self.0` is the open job handle owned by this value.
            unsafe { TerminateJobObject(self.0, 1) != 0 }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closes the handle opened in `with_process`, once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
