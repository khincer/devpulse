use std::{collections::BTreeMap, env, fs, io::Read, path::Path};

use devpulse_core::{CoreError, ProjectRootResolver};
use serde::Serialize;
use specta::Type;
use zeroize::Zeroizing;

use crate::LocalProjectRoot;

const MAX_FILE_BYTES: u64 = 128 * 1024;
const MAX_ENV_FILES: usize = 64;

#[derive(Debug, Serialize, Type)]
pub struct ProjectEnvReport {
    pub files: Vec<EnvFileSummary>,
    pub os_names: Vec<String>,
}

#[derive(Debug, Serialize, Type)]
pub struct EnvFileSummary {
    pub name: String,
    pub entries: Vec<EnvEntry>,
}

#[derive(Debug, Serialize, Type)]
pub struct EnvEntry {
    pub name: String,
    pub has_value: bool,
}

pub async fn inspect_project_env(root: &Path) -> Result<ProjectEnvReport, CoreError> {
    if LocalProjectRoot.resolve(root).await? != root {
        return Err(CoreError::InvalidProjectFolder);
    }
    let root = root.to_owned();
    let files = tokio::task::spawn_blocking(move || inspect_files(&root))
        .await
        .map_err(|_| CoreError::InvalidProjectFolder)??;

    let mut os_names: Vec<_> = env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    os_names.sort_unstable();
    os_names.dedup();

    Ok(ProjectEnvReport { files, os_names })
}

fn inspect_files(root: &Path) -> Result<Vec<EnvFileSummary>, CoreError> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root).map_err(|_| CoreError::InvalidProjectFolder)? {
        let Ok(entry) = entry else { continue };
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let filter_name = name.to_ascii_lowercase();
        if filter_name != ".env" && !filter_name.starts_with(".env.") {
            continue;
        }

        let path = root.join(&name);
        let Some(file) = open_local_file(&path) else {
            continue;
        };
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_FILE_BYTES as usize + 1));
        if file
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_FILE_BYTES
        {
            continue;
        }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            files.push(EnvFileSummary {
                name,
                entries: summarize(text),
            });
        }
        if files.len() == MAX_ENV_FILES {
            break;
        }
    }
    files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

#[cfg(windows)]
pub(crate) fn open_local_file(path: &Path) -> Option<fs::File> {
    use std::ffi::OsString;
    use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle, GetFinalPathNameByHandleW,
    };

    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The live file owns this handle and both output buffers outlive their calls.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
    {
        return None;
    }
    let mut target = vec![0u16; 32_768];
    let len =
        unsafe { GetFinalPathNameByHandleW(handle, target.as_mut_ptr(), target.len() as u32, 0) }
            as usize;
    if len == 0 || len >= target.len() {
        return None;
    }
    let canonical = OsString::from_wide(&target[..len]);
    (Path::new(&canonical) == path).then_some(file)
}

#[cfg(unix)]
pub(crate) fn open_local_file(path: &Path) -> Option<fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let opened = file.metadata().ok()?;
    let current = fs::symlink_metadata(path).ok()?;
    (opened.is_file()
        && opened.nlink() == 1
        && (opened.dev(), opened.ino()) == (current.dev(), current.ino())
        && fs::canonicalize(path).ok()? == path)
        .then_some(file)
}

fn summarize(text: &str) -> Vec<EnvEntry> {
    let mut entries = BTreeMap::new();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        let line = line
            .strip_prefix("export")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim_end();
        if !valid_name(name) {
            continue;
        }
        let value = value.trim_start();
        let has_value = match value.as_bytes().first() {
            Some(quote @ (b'\'' | b'"')) => {
                quoted_has_value(*quote, &value.as_bytes()[1..], &mut lines)
            }
            Some(b'#') | None => Some(false),
            _ => Some(true),
        };
        if let Some(has_value) = has_value {
            entries.insert(name.to_owned(), has_value);
        }
    }
    entries
        .into_iter()
        .map(|(name, has_value)| EnvEntry { name, has_value })
        .collect()
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn quoted_has_value<'a>(
    quote: u8,
    mut line: &'a [u8],
    lines: &mut std::str::Lines<'a>,
) -> Option<bool> {
    let mut has_value = false;
    loop {
        let mut escaped = false;
        for &byte in line {
            if !escaped && byte == quote {
                return Some(has_value);
            }
            has_value = true;
            escaped = !escaped && byte == b'\\';
        }
        line = lines.next()?.as_bytes();
        has_value = true;
    }
}
