use std::{collections::HashSet, fs::Metadata};

#[cfg(windows)]
pub(super) fn write_manifest(
    root: &std::path::Path,
    bytes: &[u8],
    previous: Option<&[u8]>,
) -> Result<(), devpulse_core::CoreError> {
    use std::{fs, io::Write, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

    use super::{INVALID_CONFIG, read_manifest};

    // Pin every movable ancestor top-down before opening or creating descendants.
    let mut ancestors: Vec<_> = root
        .ancestors()
        .filter(|path| path.file_name().is_some())
        .collect();
    ancestors.reverse();
    let _root_handles: Vec<_> = ancestors
        .into_iter()
        .map(|path| pin_directory(path).ok_or(INVALID_CONFIG))
        .collect::<Result<_, _>>()?;
    let directory = root.join(".devpulse");
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(INVALID_CONFIG),
    }
    let _directory_handle = pin_directory(&directory).ok_or(INVALID_CONFIG)?;
    let manifest = directory.join("monitors.json");
    let staging = directory.join(format!(".monitors-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .map_err(|_| INVALID_CONFIG)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = (|| {
        written.map_err(|_| INVALID_CONFIG)?;
        // Recheck the complete manifest before replacing it, including unrelated checks.
        if read_manifest(root)?.as_deref().map(Vec::as_slice) != previous {
            return Err(INVALID_CONFIG);
        }
        let from: Vec<_> = staging.as_os_str().encode_wide().chain([0]).collect();
        let to: Vec<_> = manifest.as_os_str().encode_wide().chain([0]).collect();
        let flags = if previous.is_some() {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
        // Both inputs are NUL-terminated paths in the same pinned directory.
        // Without replace, a manifest created elsewhere since the read wins.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err(INVALID_CONFIG);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

#[cfg(windows)]
fn pin_directory(path: &std::path::Path) -> Option<std::fs::File> {
    use std::{
        ffi::OsString,
        fs,
        os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW,
    };

    // Do not share deletion; keep the checked directory in place through publication.
    let handle = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let metadata = handle.metadata().ok()?;
    if !metadata.is_dir() || is_link(&metadata) {
        return None;
    }
    let mut target = vec![0; 32_768];
    // The file owns the handle; the buffer stays live for the entire call.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            handle.as_raw_handle(),
            target.as_mut_ptr(),
            target.len() as u32,
            0,
        )
    } as usize;
    if length == 0 || length >= target.len() {
        return None;
    }
    let actual = OsString::from_wide(&target[..length]);
    (Path::new(&actual) == path).then_some(handle)
}

#[cfg(not(windows))]
pub(super) fn write_manifest(
    _root: &std::path::Path,
    _bytes: &[u8],
    _previous: Option<&[u8]>,
) -> Result<(), devpulse_core::CoreError> {
    // The desktop product is Windows-only. Do not use an unconfined path-based fallback.
    Err(super::INVALID_CONFIG)
}

#[cfg(windows)]
pub(super) fn is_link(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(super) fn is_link(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
pub(super) fn running_executables() -> Option<HashSet<String>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };

    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // The snapshot owns a Win32 handle that must be closed on every exit.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut names = HashSet::new();
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|&code| code == 0)
            .unwrap_or(entry.szExeFile.len());
        let units = &entry.szExeFile[..length];
        if units.iter().all(|&unit| unit <= 0x7f) {
            let name: String = units
                .iter()
                .map(|&unit| (unit as u8).to_ascii_lowercase() as char)
                .collect();
            names.insert(name);
        }
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    (unsafe { GetLastError() } == ERROR_NO_MORE_FILES).then_some(names)
}

#[cfg(not(windows))]
pub(super) fn running_executables() -> Option<HashSet<String>> {
    None
}
