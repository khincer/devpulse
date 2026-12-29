use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};

use cap_primitives::{
    ambient_authority,
    fs::{FollowSymlinks, open_ambient_dir, open_dir_nofollow, stat},
};
use devpulse_core::CoreError;
use serde::Serialize;

#[cfg(windows)]
#[path = "terraform_discovery_windows.rs"]
mod windows;

#[derive(PartialEq, Eq)]
enum EntryKind {
    File,
    /// A link to a file. Unix also reports folder links here, because telling them apart
    /// would mean reading the target.
    Link,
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
            } else if kind.is_symlink() {
                EntryKind::Link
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

/// Directory entries one scan may read, counting excluded ones and entries read again.
const ENTRY_LIMIT: usize = 32_768;
/// Entries a subtree may read before its siblings get a turn.
const TURN: usize = 64;
const DEPTH_LIMIT: usize = 32;
const PATH_LIMIT: usize = 512;
/// The longest working directory, in UTF-16 units, that Windows starts a process in. It
/// applies even to `\\?\` paths and with long paths enabled.
#[cfg(windows)]
const WORKING_DIRECTORY_LIMIT: usize = 258;
const EXCLUDED_DIRECTORIES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".next",
    ".terraform",
    ".terragrunt-cache",
    ".turbo",
    ".venv",
    "__pycache__",
    "dist",
    "node_modules",
    "target",
];

#[derive(Debug, Default, PartialEq, Eq, Serialize, specta::Type)]
pub struct TerraformModules {
    /// Slash-separated project-relative paths. The empty path is the project root.
    pub directories: Vec<String>,
    /// Some folders were not read, because of a limit or an error. Skipping linked folders,
    /// generated folders, and nested repositories does not make a scan incomplete.
    pub incomplete: bool,
}

pub fn discover_terraform_modules(root: &Path) -> Result<TerraformModules, CoreError> {
    discover_within(root, ENTRY_LIMIT)
}

fn discover_within(root: &Path, limit: usize) -> Result<TerraformModules, CoreError> {
    let ancestry = open_root(root)?;
    let handle = ancestry.last().expect("root directory is held");
    let mut scan = Scan {
        remaining: limit,
        result: TerraformModules::default(),
    };
    let mut root = Directory::new(String::new(), String::new(), 0);
    scan.list(&mut root, handle)
        .map_err(|_| CoreError::InvalidProjectFolder)?;
    while scan.remaining > 0 && !root.finished() {
        scan.advance(&mut root, handle, TURN);
    }
    scan.result.incomplete |= !root.finished();
    scan.result.directories.sort_unstable();
    Ok(scan.result)
}

/// Accepts only a directory that discovery could have listed, and only as it is right now.
pub(crate) fn resolve_terraform_directory(
    root: &Path,
    directory: &str,
) -> Result<PathBuf, CoreError> {
    let unavailable = |_| CoreError::TerraformDirectoryUnavailable;
    let mut ancestry = open_root(root)?;
    let mut path = root.to_owned();
    if directory.len() > PATH_LIMIT {
        return Err(CoreError::TerraformDirectoryUnavailable);
    }
    for name in directory.split('/').filter(|_| !directory.is_empty()) {
        if matches!(name, "" | "." | "..") || !is_plain_name(name) || excluded(name) {
            return Err(CoreError::TerraformDirectoryUnavailable);
        }
        let parent = ancestry.last().expect("root directory is held");
        let handle = open_plain_directory(parent, Path::new(name)).map_err(unavailable)?;
        if is_repository(&handle).map_err(unavailable)? {
            return Err(CoreError::TerraformDirectoryUnavailable);
        }
        ancestry.push(handle);
        path.push(name);
    }

    let mut remaining = ENTRY_LIMIT;
    let mut found = false;
    visit_entries(ancestry.last().expect("root directory is held"), |entry| {
        found = matches!(entry, Ok((name, kind)) if is_configuration(&name, &kind));
        remaining -= 1;
        !found && remaining > 0
    })
    .map_err(unavailable)?;
    // Windows also opens a folder by other spellings of its name. Only the real one is accepted.
    if !found || fs::canonicalize(&path).map_err(unavailable)? != path {
        return Err(CoreError::TerraformDirectoryUnavailable);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if path.as_os_str().encode_wide().count() > WORKING_DIRECTORY_LIMIT {
            return Err(CoreError::TerraformDirectoryTooLong);
        }
    }
    Ok(path)
}

/// Opens every folder from the drive down to the project root without following links. The
/// last handle is the root; the others keep its ancestors open.
fn open_root(root: &Path) -> Result<Vec<File>, CoreError> {
    #[cfg(windows)]
    if !crate::folders::local_drive(root) {
        return Err(CoreError::InvalidProjectFolder);
    }
    if !root.is_absolute() {
        return Err(CoreError::InvalidProjectFolder);
    }

    let mut components = root.components().peekable();
    let mut volume = PathBuf::new();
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
    Ok(ancestry)
}

/// A folder with work left. It stays closed between turns, so only the folders on the path
/// to the current one are open.
struct Directory {
    relative: String,
    name: String,
    depth: usize,
    /// Entries already read, or `None` once the listing has ended.
    listed: Option<usize>,
    listing_cost: usize,
    has_configuration: bool,
    /// Subfolders with work left, ordered by the entries read inside them, then by discovery.
    children: BTreeMap<(usize, usize), Directory>,
    /// Every subfolder found so far, finished or not, so none is scanned twice.
    discovered: HashSet<String>,
}

impl Directory {
    fn new(relative: String, name: String, depth: usize) -> Self {
        Self {
            relative,
            name,
            depth,
            listed: Some(0),
            listing_cost: 0,
            has_configuration: false,
            children: BTreeMap::new(),
            discovered: HashSet::new(),
        }
    }

    fn finished(&self) -> bool {
        self.listed.is_none() && self.children.is_empty()
    }
}

struct Scan {
    remaining: usize,
    result: TerraformModules,
}

impl Scan {
    /// Spends about `turn` entries inside this folder and returns how many it used. The work
    /// that has used the least so far always goes next, whether that is a subfolder or the
    /// folder's own listing, so no large subtree can use up the scan before its siblings run.
    fn advance(&mut self, directory: &mut Directory, handle: &File, turn: usize) -> usize {
        let mut spent = 0;
        while spent < turn && self.remaining > 0 {
            let next_child = directory
                .children
                .first_key_value()
                .map(|(&(cost, _), _)| cost);
            let list_next = directory.listed.is_some()
                && next_child.is_none_or(|cost| directory.listing_cost <= cost);
            if list_next {
                match self.list(directory, handle) {
                    Ok(cost) => spent += cost,
                    Err(_) => {
                        self.result.incomplete = true;
                        directory.listed = None;
                    }
                }
                continue;
            }
            let Some(((cost, order), mut child)) = directory.children.pop_first() else {
                break;
            };
            let used = match open_plain_directory(handle, Path::new(&child.name)) {
                Ok(handle) => self.advance(&mut child, &handle, turn - spent),
                Err(_) => {
                    self.result.incomplete = true;
                    self.remaining -= 1;
                    spent += 1;
                    continue;
                }
            };
            spent += used;
            if !child.finished() {
                directory.children.insert((cost + used, order), child);
            }
        }
        spent
    }

    /// Reads further into a folder's own entries and returns how many it read. Continuing
    /// starts over with twice the reach each time, so waiting folders need no open handle and
    /// the repeated work stays proportional. The known entries are checked again rather than
    /// skipped by position, because the folder can change between passes.
    fn list(&mut self, directory: &mut Directory, handle: &File) -> io::Result<usize> {
        let known = directory.listed.unwrap_or_default();
        let mut cost = 0;
        if known == 0 && directory.depth > 0 {
            // Settled before any entry is classified, so a copy is never partly reported.
            self.remaining -= 1;
            cost = 1;
            if is_repository(handle)? {
                directory.listed = None;
                return Ok(cost);
            }
        }
        let reach = TURN.max(known * 2).min(self.remaining);
        if reach <= known {
            directory.listed = None;
            self.result.incomplete = true;
            return Ok(cost);
        }

        let mut position = 0;
        let mut ended = true;
        let mut found_configuration = false;
        let mut names = Vec::new();
        let result = visit_entries(handle, |entry| {
            if position == reach {
                ended = false;
                return false;
            }
            position += 1;
            let Ok((name, kind)) = entry else {
                self.result.incomplete = true;
                return true;
            };
            if is_configuration(&name, &kind) {
                found_configuration = true;
            } else if kind == EntryKind::Directory {
                if let Some(name) = name.to_str().filter(|name| is_plain_name(name)) {
                    if !excluded(name) {
                        names.push(name.to_owned());
                    }
                } else {
                    self.result.incomplete = true;
                }
            }
            true
        });
        self.remaining -= position;
        cost += position;
        directory.listing_cost += cost;
        directory.listed = (!ended).then_some(reach);
        if found_configuration && !directory.has_configuration {
            directory.has_configuration = true;
            self.result.directories.push(directory.relative.clone());
        }

        names.sort_unstable();
        for name in names {
            if !directory.discovered.insert(name.clone()) {
                continue;
            }
            let relative = if directory.relative.is_empty() {
                name.clone()
            } else {
                format!("{}/{name}", directory.relative)
            };
            if directory.depth == DEPTH_LIMIT || relative.len() > PATH_LIMIT {
                self.result.incomplete = true;
                continue;
            }
            directory.children.insert(
                (0, directory.discovered.len()),
                Directory::new(relative, name, directory.depth + 1),
            );
        }
        result.map(|()| cost)
    }
}

/// A clone, submodule, or linked worktree has its own `.git` folder or file.
fn is_repository(directory: &File) -> io::Result<bool> {
    match stat(directory, Path::new(".git"), FollowSymlinks::No) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Rejects separators, alternate streams, and names that cannot be shown safely.
fn is_plain_name(name: &str) -> bool {
    !name.contains(['\\', ':']) && !name.chars().any(char::is_control)
}

/// Terraform follows file links, so a linked file counts as configuration being present.
fn is_configuration(name: &OsStr, kind: &EntryKind) -> bool {
    let name = name.as_encoded_bytes();
    matches!(kind, EntryKind::File | EntryKind::Link)
        && !name.starts_with(b".")
        && (name.ends_with(b".tf") || name.ends_with(b".tf.json"))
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

#[cfg(test)]
#[path = "terraform_discovery_tests.rs"]
mod tests;
