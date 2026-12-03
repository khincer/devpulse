use std::{
    env,
    ffi::{OsStr, c_void},
    fs,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
        OPEN_EXISTING, ReadFile,
    },
    System::{
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Pipes::{CreatePipe, PeekNamedPipe},
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION,
            ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};
use zeroize::Zeroizing;

use super::{
    TerraformOutcome, TerraformPreview, inherit_key, summarize, supported_backend, without_counts,
};

const PLAN_ARGS: &[&str] = &[
    "plan",
    "-json",
    "-input=false",
    "-no-color",
    "-detailed-exitcode",
    "-lock-timeout=5s",
];
const STDOUT_LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn preview(root: &Path, deadline: Instant, cancelled: &AtomicBool) -> TerraformPreview {
    let result = (|| {
        if !local_drive(root)
            || fs::canonicalize(root).ok().as_deref() != Some(root)
            || !root.is_dir()
        {
            return Err(TerraformOutcome::Failed);
        }
        if !supported_backend(root) {
            return Err(TerraformOutcome::UnsupportedBackend);
        }
        let executable = terraform_executable(root).ok_or(TerraformOutcome::CliUnavailable)?;
        capture(
            &executable,
            root,
            PLAN_ARGS,
            deadline,
            cancelled,
            STDOUT_LIMIT,
        )
    })();
    match result {
        Ok(captured) => summarize(captured.code, &captured.stdout),
        Err(outcome) => without_counts(outcome),
    }
}

fn local_drive(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let drive = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // GetDriveTypeW only dereferences the NUL-terminated drive name.
    matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3)
}

fn terraform_executable(root: &Path) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .filter(|candidate| candidate.is_absolute() && local_drive(candidate))
        .filter_map(|candidate| candidate.join("terraform.exe").canonicalize().ok())
        .find(|candidate| {
            !candidate.starts_with(root)
                && local_drive(candidate)
                && candidate.is_file()
                && candidate
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        })
}

pub(super) struct Capture {
    pub(super) code: u32,
    pub(super) stdout: Zeroizing<Vec<u8>>,
}

pub(super) fn capture(
    executable: &Path,
    root: &Path,
    args: &[&str],
    deadline: Instant,
    cancelled: &AtomicBool,
    limit: usize,
) -> Result<Capture, TerraformOutcome> {
    let failed = || TerraformOutcome::Failed;
    let job = kill_on_close_job().ok_or_else(failed)?;
    let (read, write, discard) = streams().ok_or_else(failed)?;
    let handles = [write.as_raw_handle(), discard.as_raw_handle()];
    let jobs = [job.as_raw_handle()];
    let mut attributes = AttributeList::new().ok_or_else(failed)?;
    attributes
        .set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)
        .ok_or_else(failed)?;
    attributes
        .set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)
        .ok_or_else(failed)?;

    let app = wide_nul(executable.as_os_str());
    let directory = wide_nul(root.as_os_str());
    let mut command_line: Vec<u16> = std::iter::once(b'"' as u16)
        .chain(executable.as_os_str().encode_wide())
        .chain(std::iter::once(b'"' as u16))
        .collect();
    for arg in args {
        command_line.push(b' ' as u16);
        command_line.extend(arg.encode_utf16());
    }
    command_line.push(0);
    let environment = environment();
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = discard.as_raw_handle();
    startup.StartupInfo.hStdOutput = write.as_raw_handle();
    startup.StartupInfo.hStdError = discard.as_raw_handle();
    startup.lpAttributeList = attributes.as_ptr();
    let mut info = PROCESS_INFORMATION::default();
    check_deadline(deadline, cancelled)?;
    // The kernel assigns the job at creation. The initial thread cannot run before we check
    // the deadline again, and only the explicitly listed pipe and NUL handles are inherited.
    let created = unsafe {
        CreateProcessW(
            app.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    if created == 0 {
        return Err(failed());
    }
    // CreateProcessW returned ownership of both handles, and the child belongs to the live job.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    drop(attributes);
    drop(write);
    drop(discard);
    check_deadline(deadline, cancelled)?;
    if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
        return Err(failed());
    }
    drop(thread);

    let mut output = Zeroizing::new(vec![0; limit]);
    let mut len = 0;
    loop {
        check_deadline(deadline, cancelled)?;
        drain_pipe(
            read.as_raw_handle(),
            &mut output,
            &mut len,
            deadline,
            cancelled,
        )?;
        match unsafe { WaitForSingleObject(process.as_raw_handle(), 10) } {
            WAIT_TIMEOUT => (),
            WAIT_OBJECT_0 => break,
            _ => return Err(failed()),
        }
    }
    // Descendants can keep the write handle open after the plan exits.
    drop(job);
    drain_pipe(
        read.as_raw_handle(),
        &mut output,
        &mut len,
        deadline,
        cancelled,
    )?;
    let mut code = 0;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Err(failed());
    }
    output.truncate(len);
    Ok(Capture {
        code,
        stdout: output,
    })
}

fn check_deadline(deadline: Instant, cancelled: &AtomicBool) -> Result<(), TerraformOutcome> {
    if Instant::now() >= deadline || cancelled.load(Ordering::Acquire) {
        Err(TerraformOutcome::TimedOut)
    } else {
        Ok(())
    }
}

fn drain_pipe(
    read: HANDLE,
    output: &mut [u8],
    len: &mut usize,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<(), TerraformOutcome> {
    loop {
        check_deadline(deadline, cancelled)?;
        let mut available = 0;
        // Read only bytes the kernel reports as ready, so a quiet child cannot block the deadline.
        if unsafe { PeekNamedPipe(read, null_mut(), 0, null_mut(), &mut available, null_mut()) }
            == 0
        {
            return if unsafe { GetLastError() } == ERROR_BROKEN_PIPE {
                Ok(())
            } else {
                Err(TerraformOutcome::Failed)
            };
        }
        if available == 0 {
            return Ok(());
        }
        if available as usize > output.len() - *len {
            return Err(TerraformOutcome::InvalidOutput);
        }
        let mut read_count = 0;
        if unsafe {
            ReadFile(
                read,
                output[*len..].as_mut_ptr(),
                available,
                &mut read_count,
                null_mut(),
            )
        } == 0
        {
            return Err(TerraformOutcome::Failed);
        }
        *len += read_count as usize;
    }
}

fn kill_on_close_job() -> Option<OwnedHandle> {
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return None;
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return None;
    }
    Some(job)
}

fn streams() -> Option<(OwnedHandle, OwnedHandle, OwnedHandle)> {
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let mut read = null_mut();
    let mut write = null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, &security, 0) } == 0 {
        return None;
    }
    let read = unsafe { OwnedHandle::from_raw_handle(read) };
    let write = unsafe { OwnedHandle::from_raw_handle(write) };
    if unsafe { SetHandleInformation(read.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return None;
    }
    let dev_null = wide_nul(OsStr::new("NUL"));
    let discard = unsafe {
        CreateFileW(
            dev_null.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &security,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if discard == INVALID_HANDLE_VALUE {
        return None;
    }
    Some((read, write, unsafe {
        OwnedHandle::from_raw_handle(discard)
    }))
}

struct AttributeList(Vec<usize>);

impl AttributeList {
    fn new() -> Option<Self> {
        let mut bytes = 0;
        // The first call obtains the required size; the second uses aligned stable backing storage.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes) };
        if bytes == 0 {
            return None;
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut bytes)
        } == 0
        {
            return None;
        }
        Some(Self(storage))
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set(&mut self, key: u32, value: &[HANDLE]) -> Option<()> {
        // Callers keep the handle arrays live until after the attribute list is destroyed.
        (unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                key as usize,
                value.as_ptr().cast::<c_void>(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        } != 0)
            .then_some(())
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

fn wide_nul(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn environment() -> Zeroizing<Vec<u16>> {
    let mut variables: Vec<_> = env::vars_os()
        .filter(|(key, _)| inherit_key(&key.to_string_lossy()))
        .collect();
    variables.extend([
        ("TF_IN_AUTOMATION".into(), "1".into()),
        ("TF_INPUT".into(), "0".into()),
        ("CHECKPOINT_DISABLE".into(), "1".into()),
    ]);
    variables.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut block = Zeroizing::new(Vec::new());
    for (key, value) in variables {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}
