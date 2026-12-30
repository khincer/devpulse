//! Owns a process and everything it starts. Closing the last handle, which Windows also does
//! when Devpulse crashes, ends them all.
use std::{
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::{null, null_mut},
    time::Duration,
};

use tokio::{
    process::{Child, Command},
    time::{Instant, sleep},
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
        },
    },
};

pub struct ProcessJob(OwnedHandle);

impl ProcessJob {
    pub fn new() -> io::Result<Self> {
        Self::with_limits(JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default())
    }

    /// A job that refuses any process beyond `limit` running ones.
    pub fn with_process_limit(limit: u32) -> io::Result<Self> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = limit;
        Self::with_limits(limits)
    }

    fn with_limits(mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION) -> io::Result<Self> {
        // SAFETY: Null attributes and name create an unnamed job with a private handle.
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a new owned handle.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: The structure matches the information class and outlives the call.
        succeeded(unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;
        Ok(job)
    }

    /// Starts `command` inside the job, without a window. Nothing runs before it belongs to
    /// the job, so nothing it starts can escape. Replaces any creation flags set on `command`.
    ///
    /// Not async, so dropping a caller cannot leave the process suspended halfway.
    pub fn spawn(&self, mut command: Command) -> io::Result<Child> {
        let mut child = command
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .spawn()?;
        if let Err(error) = self.admit(&child) {
            // A refused process stays suspended, even one beyond a process limit. Only
            // this ends it.
            let _ = child.start_kill();
            return Err(error);
        }
        Ok(child)
    }

    /// Lets a suspended process run, but only once it is in the job.
    fn admit(&self, child: &Child) -> io::Result<()> {
        let (Some(process), Some(id)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the process is already gone"));
        };
        self.assign(process)?;
        resume(id)
    }

    /// Descendants started after this belong to the job too.
    pub(crate) fn assign(&self, process: RawHandle) -> io::Result<()> {
        // SAFETY: The caller passes the live handle of a process it owns.
        succeeded(unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) })
    }

    pub fn terminate(&self) {
        // SAFETY: The job handle is live. `wait_empty` reports whether this worked.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }

    /// Whether every process in the job is confirmed gone.
    pub async fn wait_empty(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if self.active().is_ok_and(|active| active == 0) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn active(&self) -> io::Result<u32> {
        let mut usage = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: The structure matches the information class and is writable.
        succeeded(unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut usage).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        })?;
        Ok(usage.ActiveProcesses)
    }
}

/// Resumes the only thread of a process created suspended.
fn resume(process_id: u32) -> io::Result<()> {
    // SAFETY: A thread snapshot takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateToolhelp32Snapshot returned a new owned handle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // The snapshot holds the threads of every process.
    // SAFETY: The snapshot is live and the entry is writable and states its size.
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 && entry.th32OwnerProcessID != process_id {
        // SAFETY: As above.
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    if found == 0 {
        return Err(io::Error::other("the suspended process has no thread"));
    }
    // SAFETY: Takes no pointers.
    let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
    if thread.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenThread returned a new owned handle.
    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
    // SAFETY: The thread handle is live and may resume the thread.
    let suspensions = unsafe { ResumeThread(thread.as_raw_handle()) };
    // The count before this call is 1 only for the thread we created suspended, now running.
    // At 0 it was never suspended, so code may have run outside the job, or it is a thread
    // other software added. Above 1 it is still suspended.
    match suspensions {
        1 => Ok(()),
        u32::MAX => Err(io::Error::last_os_error()),
        count => Err(io::Error::other(format!(
            "the new process's thread had a suspend count of {count}, not 1"
        ))),
    }
}

fn succeeded(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
