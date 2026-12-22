use std::{
    ffi::OsString,
    fs::File,
    io,
    path::{Component, Path},
};

use cap_primitives::{
    ambient_authority,
    fs::{open_ambient_dir, open_dir_nofollow},
};
use devpulse_core::CoreError;
use serde::Serialize;

#[cfg(windows)]
#[path = "terraform_discovery_windows.rs"]
mod windows;

#[derive(PartialEq, Eq)]
enum EntryKind {
    File,
    Directory,
    Skip,
}

type Entry = io::Result<(OsString, EntryKind)>;

#[cfg(not(windows))]
fn visit_entries(directory: &File, mut visit: impl FnMut(Entry) -> bool) -> io::Result<()> {
    for entry in cap_primitives::fs::read_base_dir(directory)? {
        let entry = entry.and_then(|entry| {
            let kind = entry.file_type()?;
            let kind = if kind.is_file() {
                EntryKind::File
            } else if kind.is_dir() {
                EntryKind::Directory
            } else {
                EntryKind::Skip
            };
            Ok((entry.file_name(), kind))
        });
        if !visit(entry) {
            break;
        }
    }
    Ok(())
}

#[cfg(windows)]
use windows::visit_entries;

const ENTRY_LIMIT: usize = 4_096;
const DEPTH_LIMIT: usize = 32;
const PATH_LIMIT: usize = 512;
const EXCLUDED_DIRECTORIES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".terraform",
    "dist",
    "node_modules",
    "target",
];

#[derive(Debug, Default, PartialEq, Eq, Serialize, specta::Type)]
pub struct TerraformModules {
    /// Slash-separated project-relative paths. The empty path is the project root.
    pub directories: Vec<String>,
    pub incomplete: bool,
}

pub fn discover_terraform_modules(root: &Path) -> Result<TerraformModules, CoreError> {
    #[cfg(windows)]
    if !crate::folders::local_drive(root) {
        return Err(CoreError::InvalidProjectFolder);
    }
    if !root.is_absolute() {
        return Err(CoreError::InvalidProjectFolder);
    }

    let mut components = root.components().peekable();
    let mut volume = std::path::PathBuf::new();
    while components
        .peek()
        .is_some_and(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
    {
        volume.push(components.next().expect("peeked component").as_os_str());
    }
    let mut ancestry = vec![
        open_ambient_dir(&volume, ambient_authority())
            .map_err(|_| CoreError::InvalidProjectFolder)?,
    ];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(CoreError::InvalidProjectFolder);
        };
        let parent = ancestry.last().expect("drive directory is held");
        ancestry.push(
            open_plain_directory(parent, Path::new(name))
                .map_err(|_| CoreError::InvalidProjectFolder)?,
        );
    }

    let directory = ancestry.last().expect("root directory is held");
    let mut scan = Scan {
        remaining: ENTRY_LIMIT,
        result: TerraformModules::default(),
    };
    scan.directory(directory, "", 0)
        .map_err(|_| CoreError::InvalidProjectFolder)?;
    scan.result.directories.sort_unstable();
    Ok(scan.result)
}

struct Scan {
    remaining: usize,
    result: TerraformModules,
}

impl Scan {
    fn directory(&mut self, directory: &File, relative: &str, depth: usize) -> io::Result<()> {
        let mut found_config = false;
        let mut children = Vec::new();
        let mut truncated = false;
        visit_entries(directory, |entry| {
            let Some(remaining) = self.remaining.checked_sub(1) else {
                truncated = true;
                return false;
            };
            self.remaining = remaining;
            let Ok((name, kind)) = entry else {
                self.result.incomplete = true;
                return true;
            };
            let encoded = name.as_encoded_bytes();
            if kind == EntryKind::File
                && !encoded.starts_with(b".")
                && (encoded.ends_with(b".tf") || encoded.ends_with(b".tf.json"))
            {
                found_config = true;
            } else if kind == EntryKind::Directory {
                if let Some(name) = name.to_str().filter(|name| {
                    !name.contains(['\\', ':']) && !name.chars().any(char::is_control)
                }) {
                    if !excluded(name) {
                        children.push(name.to_owned());
                    }
                } else {
                    self.result.incomplete = true;
                }
            }
            true
        })?;
        if truncated {
            self.result.incomplete = true;
            return Ok(());
        }

        if found_config {
            self.result.directories.push(relative.to_owned());
        }
        children.sort_unstable();
        for name in children {
            let child_path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if depth == DEPTH_LIMIT || child_path.len() > PATH_LIMIT || self.remaining == 0 {
                self.result.incomplete = true;
                continue;
            }
            if open_plain_directory(directory, Path::new(&name))
                .and_then(|child| self.directory(&child, &child_path, depth + 1))
                .is_err()
            {
                self.result.incomplete = true;
            }
        }
        Ok(())
    }
}

fn open_plain_directory(parent: &File, name: &Path) -> std::io::Result<File> {
    let directory = open_dir_nofollow(parent, name)?;
    let metadata = directory.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
    }
    if !metadata.is_dir() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
    }
    Ok(directory)
}

fn excluded(name: &str) -> bool {
    EXCLUDED_DIRECTORIES.iter().any(|excluded| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case(excluded)
        } else {
            name == *excluded
        }
    })
}
