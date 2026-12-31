//! Decides which requests of Claude can be shown to the user completely. The rest is denied:
//! whatever cannot be shown exactly as Claude Code would apply it is never offered.
//!
//! Claude Code reads and writes the file itself, after the answer. The cases of
//! `scripts/claude-conformance` that compare bytes record what it writes. A change is denied if
//! the result would differ from the request, or was not recorded.
use std::{
    borrow::Cow,
    fs::File,
    io::{self, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    time::Duration,
};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use devpulse_adapters::local_drive;
use devpulse_core::{
    APPROVAL_DETAIL_LIMIT, ApprovalDetail, ApprovalRisk, EditPlace, TOOL_TARGET_LIMIT,
    UnchangedText,
};
use serde::Deserialize;
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetFileInformationByHandle,
    },
};

use crate::{
    approval_ipc::ApprovalRequest,
    approval_request::{Shown, is_plain_relative},
    claude_cli::final_path,
    claude_provider::DENIED,
    hidden_text::is_hidden,
};

const TOOL: &str = "Devpulse does not allow this tool.";
const UNREADABLE: &str = "Devpulse could not read this request.";
const OUTSIDE: &str = "Devpulse only allows files inside the project.";
const PATH: &str = "Devpulse cannot allow this path. Use the full, plain path of the file.";
const LINK: &str = "Devpulse does not allow changes through links or short names.";
const CONTROL: &str = "Devpulse does not allow changes to this file.";
const HIDDEN: &str = "The change contains text that cannot be displayed.";
const TOO_LARGE: &str = "The change is too large to show in full. Make smaller edits.";
const FILE: &str = "Devpulse could not read this file safely.";
const LINES: &str = "Devpulse cannot show how this change treats line breaks.";
const BREAKS: &str = "Write would change the line breaks of this file. Use Edit.";
const TRAILING: &str = "Remove the spaces and tabs at the end of lines.";
const MISSING: &str = "This file does not exist.";
const EMPTY: &str = "The text to replace is empty. Use Write to create a file.";
const UNCHANGED: &str = "This edit changes nothing.";
const ABSENT: &str = "The text to replace is not in the file exactly as given.";
const AMBIGUOUS: &str =
    "The text to replace is in the file more than once. Include more of the text around it.";
const REMOVAL: &str =
    "Include the line break after the removed text, or replace the text around it.";
const NO_DEADLINE: &str = "Devpulse could not limit how long this request waits.";

/// The largest file that is read, in bytes.
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
/// In a file with Windows line breaks, the first must end within this many bytes. Claude Code
/// looks at as many UTF-16 units, which are never more than the bytes. If it finds none there, it
/// changes every one in the file.
const BREAK_SEARCH: usize = 4096;
/// Files and folders that control Claude, Git or an agent, besides those that hold secrets.
const CONTROL_NAMES: [&str; 10] = [
    ".git",
    ".claude",
    ".codex",
    ".cursor",
    ".gemini",
    "GEMINI.md",
    ".mcp.json",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
];
/// The same for files that count only in a certain folder, at any depth. In lower case.
const CONTROL_PATHS: [&str; 2] = ["/.vscode/mcp.json", "/.github/copilot-instructions.md"];
/// Files that something is likely to run without asking. Not complete.
const CODE_NAMES: [&str; 8] = [
    "package.json",
    "build.rs",
    "Makefile",
    "GNUmakefile",
    "conftest.py",
    "setup.py",
    ".envrc",
    ".devcontainer.json",
];
const CODE_EXTENSIONS: [&str; 7] = ["ps1", "psm1", "bat", "cmd", "sh", "vbs", "tf"];
/// Such as `vite.config.ts`, which its tool runs.
const CONFIG_EXTENSIONS: [&str; 6] = ["js", "ts", "mjs", "cjs", "mts", "cts"];
/// Every file in these folders, and these files, at any depth. In lower case.
const CODE_PATHS: [&str; 6] = [
    "/.github/workflows/",
    "/.husky/",
    "/.vscode/",
    "/.devcontainer/",
    "/.cargo/config.toml",
    "/.cargo/config",
];

/// What was at the path when the change was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetState {
    Absent,
    File {
        volume: u32,
        index: u64,
        sha256: [u8; 32],
    },
}

struct Target {
    /// Relative to the root, with `/`, and as it is spelled on disk.
    path: String,
    state: TargetState,
    /// The content of an existing file.
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit<'a> {
    file_path: &'a str,
    old_string: &'a str,
    new_string: &'a str,
    #[serde(default)]
    replace_all: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write<'a> {
    file_path: &'a str,
    content: &'a str,
}

/// Shows a request completely, or returns the reason for denying it. `root` is the canonical
/// project folder. Reads files, so it blocks.
pub fn present(
    root: &Path,
    request: &ApprovalRequest,
    now: DateTime<Utc>,
    deadline: Duration,
) -> Result<Shown, &'static str> {
    let expires_at = TimeDelta::from_std(deadline)
        .ok()
        .and_then(|deadline| now.checked_add_signed(deadline))
        .ok_or(NO_DEADLINE)?
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let change = match request.tool_name.as_str() {
        "Edit" => present_edit(root, fields(request)?)?,
        "Write" => present_write(root, fields(request)?)?,
        _ => return Err(TOOL),
    };
    let path = change.target.path;
    let mut risks = vec![];
    if runs_code(&path) {
        risks.push(ApprovalRisk::RunsCode);
    }
    risks.extend(change.risk);
    Ok(Shown {
        action: change.action,
        resources: vec![path.clone()],
        detail: Some(ApprovalDetail {
            tool: request.tool_name.clone(),
            path,
            before: change.before,
            after: change.after,
            place: change.place,
            replace_all: change.replace_all,
            creates_file: change.target.state == TargetState::Absent,
            risks,
            expires_at,
        }),
        target: Some(change.target.state),
    })
}

/// Whether the change still applies to exactly what was shown. Reads the file again, so it
/// blocks. It does not check the time limit.
pub fn still_valid(root: &Path, shown: &Shown) -> bool {
    let (Some(detail), Some(state)) = (&shown.detail, &shown.target) else {
        return false;
    };
    is_plain_relative(&detail.path)
        && inspect(root, &detail.path.split('/').collect::<Vec<_>>())
            .is_ok_and(|target| target.path == detail.path && target.state == *state)
}

struct Change {
    action: String,
    target: Target,
    before: Option<String>,
    after: String,
    place: Option<EditPlace>,
    replace_all: bool,
    risk: Option<ApprovalRisk>,
}

fn present_edit(root: &Path, edit: Edit) -> Result<Change, &'static str> {
    let (old, new) = (edit.old_string, edit.new_string);
    let parts = allowed_path(root, edit.file_path)?;
    check_text(&[old, new])?;
    check_line_ends(edit.file_path, new)?;
    if old.is_empty() {
        return Err(EMPTY);
    }
    if old == new {
        return Err(UNCHANGED);
    }
    let target = inspect(root, &parts)?;
    let text = comparable(target.text.as_deref().ok_or(MISSING)?)?;
    let place = locate(&text, &edit)?;
    Ok(Change {
        action: match place.matches {
            1 => "Edit a file".into(),
            matches => format!("Edit a file, replacing {matches} matches"),
        },
        place: Some(place),
        target,
        before: Some(old.into()),
        after: new.into(),
        replace_all: edit.replace_all,
        risk: edit.replace_all.then_some(ApprovalRisk::ReplacesAllMatches),
    })
}

fn present_write(root: &Path, write: Write) -> Result<Change, &'static str> {
    let parts = allowed_path(root, write.file_path)?;
    check_text(&[write.content])?;
    check_line_ends(write.file_path, write.content)?;
    let mut target = inspect(root, &parts)?;
    let before = target.text.take();
    if let Some(current) = &before {
        if current.contains('\r') {
            // Edit refuses some of these files too.
            comparable(current)?;
            return Err(BREAKS);
        }
        check_text(&[current, write.content])?;
    }
    let (action, risk) = match before {
        Some(_) => (
            "Replace a whole file",
            Some(ApprovalRisk::ReplacesWholeFile),
        ),
        None => ("Create a file", None),
    };
    Ok(Change {
        action: action.into(),
        target,
        before,
        after: write.content.into(),
        place: None,
        replace_all: false,
        risk,
    })
}

fn fields<'a, T: Deserialize<'a>>(request: &'a ApprovalRequest) -> Result<T, &'static str> {
    // A list would be read as the fields in order.
    if !request.input.is_object() {
        return Err(UNREADABLE);
    }
    T::deserialize(&request.input).map_err(|_| UNREADABLE)
}

/// Whether these texts, shown together, look like what they are.
fn check_text(texts: &[&str]) -> Result<(), &'static str> {
    if texts.iter().map(|text| text.len()).sum::<usize>() > APPROVAL_DETAIL_LIMIT {
        return Err(TOO_LARGE);
    }
    if texts.iter().any(|text| text.chars().any(is_hidden)) {
        return Err(HIDDEN);
    }
    if texts.iter().any(|text| text.contains('\r')) {
        return Err(LINES);
    }
    Ok(())
}

/// Claude Code removes spaces at the end of lines before it asks, except in Markdown files. A
/// request that still has them elsewhere was not recorded, so what would be written is unknown.
fn check_line_ends(path: &str, new: &str) -> Result<(), &'static str> {
    let is_markdown = path.ends_with(".md") || path.ends_with(".mdx");
    if !is_markdown && new.split('\n').any(|line| line.ends_with([' ', '\t'])) {
        return Err(TRAILING);
    }
    Ok(())
}

/// The text as Claude Code compares it with a request, with `\n` as the only line break. Fails
/// if an edit would also change line breaks elsewhere in the file.
fn comparable(text: &str) -> Result<Cow<'_, str>, &'static str> {
    if !text.contains('\r') {
        return Ok(text.into());
    }
    let mixed = text.replace("\r\n", "").contains(['\r', '\n']);
    let first = text.find("\r\n").ok_or(LINES)?;
    if mixed || first + 2 > BREAK_SEARCH {
        return Err(LINES);
    }
    Ok(text.replace("\r\n", "\n").into())
}

/// Where the edit changes the [`comparable`] text, if its result is certain. Line breaks in the
/// new text become those of the file.
fn locate(text: &str, edit: &Edit) -> Result<EditPlace, &'static str> {
    let old = edit.old_string;
    let first = text.find(old).ok_or(ABSENT)?;
    if !edit.replace_all && text.rfind(old) != Some(first) {
        return Err(AMBIGUOUS);
    }
    // Claude Code would also remove the line break, and leave the matches that have none.
    if edit.new_string.is_empty() && !old.ends_with('\n') && text.contains(&format!("{old}\n")) {
        return Err(REMOVAL);
    }
    // Both fit, because the file is no longer than `FILE_LIMIT`.
    Ok(EditPlace {
        line: text[..first].matches('\n').count() as u32 + 1,
        matches: text.matches(old).count() as u32,
        around: around(text, first, edit),
    })
}

/// How many whole lines are shown on each side of an edit.
const LINES_AROUND: usize = 3;

/// The text around the match at `first`, under the same rules as the change itself. The edit is
/// still shown without it.
fn around(text: &str, first: usize, edit: &Edit) -> Option<UnchangedText> {
    let (above, below) = (&text[..first], &text[first + edit.old_string.len()..]);
    // The first of these breaks ends the line before the one in which the match begins.
    let start = above.rmatch_indices('\n').nth(LINES_AROUND);
    let above = &above[start.map_or(0, |(at, _)| at + 1)..];
    // After a line break, the line that follows is already a whole one.
    let lines = LINES_AROUND + usize::from(!edit.old_string.ends_with('\n'));
    let end = below.match_indices('\n').nth(lines - 1);
    let below = &below[..end.map_or(below.len(), |(at, _)| at + 1)];
    check_text(&[edit.old_string, edit.new_string, above, below]).ok()?;
    Some(UnchangedText {
        above: above.into(),
        below: below.into(),
    })
}

/// The parts of `path` below the root, if Claude may ask to change it. Does not look at the disk.
fn allowed_path<'a>(root: &Path, path: &'a str) -> Result<Vec<&'a str>, &'static str> {
    let root = root.to_str().and_then(split_absolute).ok_or(OUTSIDE)?;
    let (drive, parts) = split_absolute(path).ok_or(OUTSIDE)?;
    let root_parts: Vec<_> = root.1.into_iter().filter(|part| !part.is_empty()).collect();
    // A `\\?\` path is accepted for the root only. The root must be spelled exactly, because a
    // folder can tell upper and lower case apart.
    if path.starts_with('\\')
        || !drive.eq_ignore_ascii_case(root.0)
        || parts.len() <= root_parts.len()
        || !parts.starts_with(&root_parts)
    {
        return Err(OUTSIDE);
    }
    let parts = parts[root_parts.len()..].to_vec();
    if parts.iter().any(|part| part.chars().any(is_hidden)) {
        return Err(HIDDEN);
    }
    let relative = parts.join("/");
    if !is_plain_relative(&relative)
        || relative.chars().count() > TOOL_TARGET_LIMIT
        || relative.chars().any(has_other_spelling)
        || parts.iter().any(|part| is_like_short_name(part))
    {
        return Err(PATH);
    }
    if is_control_file(&parts) {
        return Err(CONTROL);
    }
    Ok(parts)
}

/// The drive, such as `C:`, and the parts after it.
fn split_absolute(path: &str) -> Option<(&str, Vec<&str>)> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let (drive, rest) = path.split_at_checked(2)?;
    let letter = drive.strip_suffix(':')?;
    let rest = rest.strip_prefix(['\\', '/'])?;
    letter
        .starts_with(|c: char| c.is_ascii_alphabetic())
        .then(|| (drive, rest.split(['\\', '/']).collect()))
}

/// The most common characters that Unicode can also write in another way, so that two files can
/// have names that look the same: Latin combining marks, Korean letters, the signs for ohm,
/// kelvin and angstrom, and compatibility ideographs. Not complete: combining marks of other
/// scripts and names already in the combined form are allowed. The version of Claude Code that
/// was checked uses a name as it is given.
fn has_other_spelling(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' | '\u{1100}'..='\u{11ff}' | '\u{2126}' | '\u{212a}' | '\u{212b}'
        | '\u{f900}'..='\u{faff}' | '\u{2f800}'..='\u{2fa1f}')
}

/// Such as `PROGRA~1`. An existing file is also compared with its real name.
fn is_like_short_name(part: &str) -> bool {
    part.split('~')
        .skip(1)
        .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Applies to files and folders with these names, at any depth.
fn is_control_file(parts: &[&str]) -> bool {
    let is_named = |part: &&str| {
        let mut names = CONTROL_NAMES.iter();
        names.any(|name| part.eq_ignore_ascii_case(name))
    };
    parts.iter().any(is_named)
        || is_below(&parts.join("/"), &CONTROL_PATHS)
        || DENIED.iter().any(|pattern| matches_denied(pattern, parts))
}

/// Whether a path is one of these files, or in one of these folders, which end with `/`.
fn is_below(path: &str, known: &[&str]) -> bool {
    let path = format!("/{}", path.to_ascii_lowercase());
    known
        .iter()
        .any(|known| path.ends_with(known) || known.ends_with('/') && path.contains(known))
}

/// For the patterns of [`DENIED`]: names after `**/`, in which `*` is any text.
fn matches_denied(pattern: &str, parts: &[&str]) -> bool {
    let names: Vec<_> = pattern.trim_start_matches("**/").split('/').collect();
    parts.windows(names.len()).any(|found| {
        let mut pairs = names.iter().zip(found);
        pairs.all(|(name, part)| matches_name(name, part))
    })
}

fn matches_name(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.to_ascii_lowercase(), name.to_ascii_lowercase());
    let Some((start, rest)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(mut name) = name.strip_prefix(start) else {
        return false;
    };
    let (between, end) = rest.rsplit_once('*').unwrap_or(("", rest));
    // The first place leaves the most text for what follows.
    for part in between.split('*') {
        match name.split_once(part) {
            Some((_, after)) => name = after,
            None => return false,
        }
    }
    name.ends_with(end)
}

fn runs_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let is = |known: &&str| name.eq_ignore_ascii_case(known);
    let ends = |extension: &&str| {
        name.rsplit_once('.')
            .is_some_and(|(_, found)| found.eq_ignore_ascii_case(extension))
    };
    let is_configuration = name
        .rsplit_once('.')
        .is_some_and(|(stem, _)| stem.to_ascii_lowercase().ends_with(".config"))
        && CONFIG_EXTENSIONS.iter().any(ends);
    CODE_NAMES.iter().any(is)
        || CODE_EXTENSIONS.iter().any(ends)
        || is_configuration
        || is_below(path, &CODE_PATHS)
}

/// Finds out what is at a path below the root, which must be made of plain parts. Fails if any
/// part is a link, and on every doubt.
fn inspect(root: &Path, parts: &[&str]) -> Result<Target, &'static str> {
    let root = Some(root)
        .filter(|root| local_drive(root))
        .and_then(Path::to_str)
        .ok_or(OUTSIDE)?;
    let root = root.strip_prefix(r"\\?\").unwrap_or(root);
    let base = format!(r"\\?\{}\", root.trim_end_matches('\\'));
    // From the target up to the deepest folder that exists.
    for existing in (0..=parts.len()).rev() {
        let is_target = existing == parts.len();
        let path = format!("{base}{}", parts[..existing].join(r"\"));
        let file = match open(&path, is_target) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(FILE),
        };
        let found = information(&file)?;
        if found.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(LINK);
        }
        // Of the opened file, so a link in any earlier part shows here.
        let real = final_path(&file).map_err(|_| FILE)?;
        let real = real.to_str().ok_or(FILE)?;
        let without_end = |path: &str| path.trim_end_matches('\\').to_owned();
        if !without_end(real).eq_ignore_ascii_case(&without_end(&path)) {
            return Err(LINK);
        }
        let is_folder = found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        if is_folder == is_target {
            return Err(FILE);
        }
        // Both have the same length, because they differ in the case of ASCII letters only.
        let real = real.get(base.len()..).unwrap_or_default();
        let spelled = real.split('\\').filter(|part| !part.is_empty());
        let path: Vec<_> = spelled.chain(parts[existing..].iter().copied()).collect();
        let path = path.join("/");
        if !is_target {
            return Ok(Target {
                path,
                state: TargetState::Absent,
                text: None,
            });
        }
        // Another name of the file can be outside the project.
        if found.nNumberOfLinks != 1 {
            return Err(LINK);
        }
        let content = read(&file)?;
        return Ok(Target {
            path,
            state: TargetState::File {
                volume: found.dwVolumeSerialNumber,
                index: u64::from(found.nFileIndexHigh) << 32 | u64::from(found.nFileIndexLow),
                sha256: sha256(&content)?,
            },
            text: Some(plain_text(content)?),
        });
    }
    Err(OUTSIDE)
}

/// Opens a file or folder, and a link as itself. While it is open, nobody can move it, and
/// nobody can write to the target. Fails if another program could write to the target.
fn open(path: &str, is_target: bool) -> io::Result<File> {
    let share = if is_target {
        FILE_SHARE_READ
    } else {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    };
    File::options()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn information(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, &'static str> {
    let mut found = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is live and the structure is writable.
    let read = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut found) };
    if read == 0 { Err(FILE) } else { Ok(found) }
}

fn read(file: &File) -> Result<Vec<u8>, &'static str> {
    let mut content = vec![];
    let read = file.take(FILE_LIMIT + 1).read_to_end(&mut content);
    match read {
        Ok(size) if size as u64 <= FILE_LIMIT => Ok(content),
        _ => Err(FILE),
    }
}

/// UTF-8 without a byte order mark, which Claude Code may keep or remove.
fn plain_text(content: Vec<u8>) -> Result<String, &'static str> {
    String::from_utf8(content)
        .ok()
        .filter(|text| !text.starts_with('\u{feff}'))
        .ok_or(FILE)
}

fn sha256(content: &[u8]) -> Result<[u8; 32], &'static str> {
    let size = u32::try_from(content.len()).map_err(|_| FILE)?;
    let mut hash = [0; 32];
    // SAFETY: Both buffers are live for the lengths passed, and SHA-256 takes no secret.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            content.as_ptr(),
            size,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    if status == 0 { Ok(hash) } else { Err(FILE) }
}

#[cfg(test)]
mod tests {
    use super::matches_name;

    #[test]
    fn a_star_matches_any_text_and_parts_never_overlap() {
        for (pattern, name) in [
            ("*.x*", "a.x"),
            ("*.x*", "a.x.old"),
            ("*.x*", ".X"),
            ("a*b*c", "abc"),
            ("a*b*c", "a-b-b-c"),
            ("a*a", "aa"),
        ] {
            assert!(matches_name(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.x*", "a.y"),
            ("*.x*", "x"),
            ("a*b*c", "acb"),
            ("a*a", "a"),
            ("a*ab*b", "aab"),
        ] {
            assert!(!matches_name(pattern, name), "{pattern} {name}");
        }
    }
}
