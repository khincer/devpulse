//! Finds the user's installed Claude Code and decides whether Devpulse may run it: a native
//! program outside every project, signed by Anthropic, in a version the conformance suite has
//! checked, and signed in with a claude.ai subscription.
//!
//! Only the program itself touches the sign-in. What it prints about the account is read for
//! three fields and dropped. It must never reach an error, a log or a `Debug` output.
//!
//! Known limit: only the program file is checked. Windows can load a DLL that someone planted
//! beside it, but that person could already change what the user runs.
use std::{
    ffi::{CStr, OsStr, OsString},
    fs::File,
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Stdio,
    ptr::null_mut,
    time::Duration,
};

use devpulse_adapters::local_drive;
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::{io::AsyncReadExt, process::Command, task::spawn_blocking, time::timeout};
use windows_sys::Win32::{
    Foundation::{
        CERT_E_REVOCATION_FAILURE, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE,
        INVALID_HANDLE_VALUE,
    },
    Security::{
        Cryptography::{
            CERT_CONTEXT, CERT_NAME_INFO, CERT_RDN_ENCODED_BLOB, CERT_RDN_TYPE_MASK,
            CryptDecodeObject, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING, X509_UNICODE_NAME,
        },
        WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
            WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_REVOKE_WHOLECHAIN,
            WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
            WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
            WTHelperProvDataFromStateData, WinVerifyTrust,
        },
    },
    Storage::FileSystem::{FILE_SHARE_READ, GetFinalPathNameByHandleW},
};

use crate::process_job::ProcessJob;

/// The versions that `scripts/claude-conformance` has passed with.
pub const VERIFIED_VERSIONS: &[&str] = &["2.1.350"];
const SIGNER: &str = "Anthropic, PBC";
const TIME_LIMIT: Duration = Duration::from_secs(10);
const OUTPUT_LIMIT: usize = 64 * 1024;
const VERSION_LIMIT: usize = 32;
/// Installs that are not a native program. Running them would start an interpreter that
/// Devpulse did not check.
const SCRIPTS: [&str; 3] = ["claude.cmd", "claude.bat", "claude.ps1"];
const COPIED: [&str; 10] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
];
const FIXED: [(&str, &str); 7] = [
    ("DISABLE_AUTOUPDATER", "1"),
    ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    // A project's own Git configuration can name a program for Git to run.
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
    // Windows otherwise looks for a program named without a path in the project first.
    ("NoDefaultCurrentDirectoryInExePath", "1"),
];

/// Never contains the email, organization, plan or path of the program.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Type)]
pub struct ClaudeReadiness {
    pub state: ReadinessState,
    /// The installed version, once a trusted program reported it.
    pub version: Option<String>,
    pub verified_version: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessState {
    GateClosed,
    NotInstalled,
    UnsupportedInstall,
    UntrustedExecutable,
    VersionNotVerified,
    NotSignedIn,
    UnsupportedSignIn,
    HelperMissing,
    /// `CLAUDE_CONFIG_DIR` names a folder that Devpulse cannot use. Ignoring it would select
    /// another sign-in than the user configured.
    UnsupportedConfigFolder,
    CheckFailed,
    Ready,
}

pub type Variables = Vec<(OsString, OsString)>;

/// Where to look for Claude Code and how to run it for a check.
#[derive(Clone)]
pub struct Lookup {
    /// The variables of Devpulse itself. Only what [`child_environment`] allows is passed on.
    pub env: Variables,
    /// Every registered project. Nothing inside one is ever run.
    pub project_roots: Vec<PathBuf>,
    /// An existing folder of Devpulse, in which the program is run.
    pub folder: PathBuf,
}

/// A program that passed every check except the sign-in. While this lives, Windows refuses to
/// change, move or delete the file and to move the folders it is in, so `path` names the
/// checked file.
pub struct CheckedCli {
    pub path: PathBuf,
    pub version: String,
    pub file: File,
    /// Resolved when the program was checked, like the folder below.
    project_roots: Vec<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`, if the user set it.
    config_folder: Option<PathBuf>,
}

struct Refused {
    state: ReadinessState,
    version: Option<String>,
}

impl From<ReadinessState> for Refused {
    fn from(state: ReadinessState) -> Self {
        Self {
            state,
            version: None,
        }
    }
}

/// How a program is checked. The app always uses [`INSTALLED`].
pub struct Checks {
    trusted: fn(&File, &Path) -> bool,
    limit: Duration,
}

static INSTALLED: Checks = Checks {
    trusted: |file, path| signer_organization(file, path).as_deref() == Some(SIGNER),
    limit: TIME_LIMIT,
};

/// Finds the program that a terminal of the user would most likely run.
pub fn find(env: &Variables, project_roots: &[PathBuf]) -> Result<PathBuf, ReadinessState> {
    let roots = resolve_roots(project_roots);
    let own = variable(env, "USERPROFILE").map(|home| Path::new(home).join(r".local\bin"));
    let on_path = variable(env, "PATH")
        .into_iter()
        .flat_map(std::env::split_paths);
    let mut unsupported = false;
    for folder in own.into_iter().chain(on_path) {
        let Some(folder) = usable(&folder, &roots) else {
            continue;
        };
        // Resolved again, because the program can itself be a link.
        if let Some(program) = usable(&folder.join("claude.exe"), &roots)
            && program.is_file()
        {
            if is_native(&program) {
                return Ok(user_path(program));
            }
            unsupported = true;
        }
        unsupported |= SCRIPTS.iter().any(|name| folder.join(name).is_file());
    }
    Err(if unsupported {
        ReadinessState::UnsupportedInstall
    } else {
        ReadinessState::NotInstalled
    })
}

/// Checks the program at `path` and holds it. Says nothing about the sign-in.
pub async fn verify(path: &Path, lookup: &Lookup) -> Result<CheckedCli, ReadinessState> {
    INSTALLED.verify(path, lookup).await
}

/// Finds and checks the installed program and asks it for the sign-in. The sign-in is never
/// remembered, because the user can change it at any time outside Devpulse.
pub async fn readiness(lookup: &Lookup) -> ClaudeReadiness {
    INSTALLED.readiness(lookup).await
}

/// The whole environment for the program, built from nothing.
pub fn child_environment(env: &Variables, checked: &CheckedCli) -> Variables {
    let roots = &checked.project_roots;
    let mut child: Variables = COPIED
        .iter()
        .filter_map(|name| Some(((*name).into(), variable(env, name)?.to_owned())))
        .collect();
    if let Some(folder) = &checked.config_folder {
        child.push(("CLAUDE_CONFIG_DIR".into(), folder.into()));
    }
    let mut folders = vec![];
    if let Some(windows) = variable(env, "SystemRoot").map(Path::new) {
        let system = windows.join("System32");
        folders.extend([system.clone(), windows.into(), system.join("Wbem")]);
    }
    folders.extend(git_folder(env, roots));
    // Fails only for a folder with a quotation mark, which Windows does not allow.
    if let Ok(path) = std::env::join_paths(folders) {
        child.push(("PATH".into(), path));
    }
    child.extend(FIXED.map(|(name, value)| (name.into(), value.into())));
    child
}

impl Checks {
    /// Lets a test program take the place of Claude Code. Not part of a release build.
    #[cfg(debug_assertions)]
    pub fn stand_in(trusted: fn(&File, &Path) -> bool, limit: Duration) -> Self {
        Self { trusted, limit }
    }

    /// See [`verify`].
    pub async fn verify(&self, path: &Path, lookup: &Lookup) -> Result<CheckedCli, ReadinessState> {
        self.check(path, lookup)
            .await
            .map_err(|refused| refused.state)
    }

    /// See [`readiness`].
    pub async fn readiness(&self, lookup: &Lookup) -> ClaudeReadiness {
        let (state, version) = match self.find_and_check(lookup).await {
            Ok(cli) => (self.sign_in(&cli, lookup).await, Some(cli.version)),
            Err(refused) => (refused.state, refused.version),
        };
        ClaudeReadiness {
            state,
            version,
            verified_version: VERIFIED_VERSIONS.join(", "),
        }
    }

    async fn find_and_check(&self, lookup: &Lookup) -> Result<CheckedCli, Refused> {
        let place = lookup.clone();
        let path = spawn_blocking(move || find(&place.env, &place.project_roots))
            .await
            .map_err(|_| ReadinessState::CheckFailed)??;
        self.check(&path, lookup).await
    }

    async fn check(&self, path: &Path, lookup: &Lookup) -> Result<CheckedCli, Refused> {
        let (path, place, trusted) = (path.to_owned(), lookup.clone(), self.trusted);
        // The signature is checked every time. That takes about half a second, but a result
        // remembered by size and date would also trust a file that was changed and dated back.
        let held = spawn_blocking(move || {
            let mut cli = hold(&path, &place.project_roots)?;
            if !trusted(&cli.file, &cli.path) {
                return Err(ReadinessState::UntrustedExecutable);
            }
            cli.config_folder = config_folder(&place.env, &cli.project_roots)?;
            Ok(cli)
        });
        let mut cli = held.await.map_err(|_| ReadinessState::CheckFailed)??;
        let output = self.run(&cli, lookup, &["--version"]).await;
        let version = output
            .filter(|(code, _)| *code == 0)
            .and_then(|(_, output)| reported_version(&output))
            .ok_or(ReadinessState::CheckFailed)?;
        if !VERIFIED_VERSIONS.contains(&version.as_str()) {
            return Err(Refused {
                state: ReadinessState::VersionNotVerified,
                version: Some(version),
            });
        }
        cli.version = version;
        Ok(cli)
    }

    async fn sign_in(&self, cli: &CheckedCli, lookup: &Lookup) -> ReadinessState {
        match self.run(cli, lookup, &["auth", "status"]).await {
            Some((code, output)) => sign_in_state(code, &output),
            None => ReadinessState::CheckFailed,
        }
    }

    /// The exit code and output of a short run. `None` says only that it did not end properly,
    /// so that nothing it printed can be repeated.
    async fn run(
        &self,
        cli: &CheckedCli,
        lookup: &Lookup,
        args: &[&str],
    ) -> Option<(i32, Vec<u8>)> {
        // Ends everything that was started whenever this returns or is dropped.
        let job = ProcessJob::new().ok()?;
        let mut command = Command::new(&cli.path);
        command
            .args(args)
            .env_clear()
            .envs(child_environment(&lookup.env, cli))
            .current_dir(&lookup.folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = job.spawn(command).ok()?;
        let mut stdout = child.stdout.take()?.take(OUTPUT_LIMIT as u64 + 1);
        let mut output = vec![];
        let read = async {
            let read = stdout.read_to_end(&mut output).await;
            if read.is_ok_and(|length| length <= OUTPUT_LIMIT) {
                return true;
            }
            // It would wait forever for the rest to be read.
            job.terminate();
            false
        };
        let exit = async {
            let status = child.wait().await;
            // A process it left behind would keep the output open.
            job.terminate();
            status
        };
        let (complete, status) = timeout(self.limit, async { tokio::join!(read, exit) })
            .await
            .ok()?;
        complete.then_some((status.ok()?.code()?, output))
    }
}

/// Opens the program so that it cannot change any more, and learns everything else about it
/// from that handle.
fn hold(path: &Path, project_roots: &[PathBuf]) -> Result<CheckedCli, ReadinessState> {
    if !path.is_absolute() || !local_drive(path) {
        return Err(ReadinessState::NotInstalled);
    }
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ReadinessState::NotInstalled,
        _ => ReadinessState::CheckFailed,
    };
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(failed)?;
    let path = final_path(&file).map_err(failed)?;
    let roots = resolve_roots(project_roots);
    if !allowed(&path, &roots) {
        return Err(ReadinessState::NotInstalled);
    }
    if !is_native(&path) {
        return Err(ReadinessState::UnsupportedInstall);
    }
    Ok(CheckedCli {
        path: user_path(path),
        version: String::new(),
        file,
        project_roots: roots,
        config_folder: None,
    })
}

/// The path of an open file, without any link.
pub(crate) fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut path = vec![0_u16; 512];
    loop {
        // SAFETY: The handle is live and the buffer is writable for the length passed.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                0,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < path.len() {
            return Ok(OsString::from_wide(&path[..length]).into());
        }
        path.resize(length + 1, 0);
    }
}

/// The folder that holds the user's settings and sign-in, if it is not the default one.
fn config_folder(env: &Variables, roots: &[PathBuf]) -> Result<Option<PathBuf>, ReadinessState> {
    match variable(env, "CLAUDE_CONFIG_DIR") {
        None => Ok(None),
        Some(folder) if folder.is_empty() => Ok(None),
        Some(folder) => usable(Path::new(folder), roots)
            .filter(|folder| folder.is_dir())
            .map(|folder| Some(user_path(folder)))
            .ok_or(ReadinessState::UnsupportedConfigFolder),
    }
}

/// The version in `2.1.350 (Claude Code)`. Anything else is not repeated anywhere.
fn reported_version(output: &[u8]) -> Option<String> {
    let version = std::str::from_utf8(output)
        .ok()?
        .split_whitespace()
        .next()?;
    let valid = version.len() <= VERSION_LIMIT
        && version.starts_with(|first: char| first.is_ascii_digit())
        && version
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, '.' | '-' | '+'));
    valid.then(|| version.into())
}

/// The only fields that are read. No `Debug`, and errors are dropped because they can quote
/// the input.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignIn {
    logged_in: bool,
    auth_method: Option<String>,
    api_provider: Option<String>,
}

fn sign_in_state(code: i32, output: &[u8]) -> ReadinessState {
    let Ok(sign_in) = serde_json::from_slice::<SignIn>(output) else {
        return ReadinessState::CheckFailed;
    };
    let subscription = sign_in.auth_method.as_deref() == Some("claude.ai")
        && sign_in.api_provider.as_deref() == Some("firstParty");
    match (sign_in.logged_in, code) {
        (false, _) => ReadinessState::NotSignedIn,
        (true, 0) if subscription => ReadinessState::Ready,
        (true, 0) => ReadinessState::UnsupportedSignIn,
        (true, _) => ReadinessState::CheckFailed,
    }
}

/// Windows does not distinguish case in names.
fn variable<'a>(env: &'a Variables, name: &str) -> Option<&'a OsStr> {
    let mut found = env
        .iter()
        .filter(|(existing, _)| existing.eq_ignore_ascii_case(name));
    found.next().map(|(_, value)| value.as_os_str())
}

/// The folder of the first `git.exe` on `PATH` that no project controls.
fn git_folder(env: &Variables, roots: &[PathBuf]) -> Option<PathBuf> {
    std::env::split_paths(variable(env, "PATH")?)
        .filter_map(|folder| usable(&folder, roots))
        .filter_map(|folder| usable(&folder.join("git.exe"), roots))
        .filter(|git| {
            git.is_file()
                && git
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("git.exe"))
        })
        .filter_map(|git| Some(user_path(git.parent()?.into())))
        // Not every program understands a quoted entry.
        .find(|folder| !folder.as_os_str().encode_wide().any(|c| c == b';' as u16))
}

/// Resolves an existing path, unless a project or another computer controls it.
fn usable(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    if !path.is_absolute() || !local_drive(path) {
        return None;
    }
    let resolved = path.canonicalize().ok()?;
    allowed(&resolved, roots).then_some(resolved)
}

/// For a path without links.
fn allowed(resolved: &Path, roots: &[PathBuf]) -> bool {
    local_drive(resolved) && !roots.iter().any(|root| is_inside(resolved, root))
}

/// A project that cannot be resolved, such as one on a disconnected drive, still excludes its
/// path as written.
fn resolve_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .map(|root| {
            root.canonicalize()
                .or_else(|_| std::path::absolute(root))
                .unwrap_or_else(|_| root.clone())
        })
        .collect()
}

fn is_inside(path: &Path, root: &Path) -> bool {
    let mut parts = path.components().map(comparable);
    root.components()
        .map(comparable)
        .all(|part| parts.next() == Some(part))
}

/// The same for every spelling of a folder.
fn comparable(part: Component) -> String {
    if let Component::Prefix(prefix) = part
        && let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = prefix.kind()
    {
        return format!("{}:", letter.to_ascii_lowercase() as char);
    }
    part.as_os_str().to_string_lossy().to_lowercase()
}

fn is_native(program: &Path) -> bool {
    program
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Without the `\\?\` prefix, which not every program understands, if that names the same file.
pub(crate) fn user_path(resolved: PathBuf) -> PathBuf {
    /// `MAX_PATH`. A longer path needs the prefix.
    const LONGEST: usize = 260;
    let plain = resolved
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .filter(|path| path.len() < LONGEST)
        .map(PathBuf::from);
    match plain {
        // Without the prefix, Windows ignores a dot or space at the end of a name.
        Some(plain) if plain.canonicalize().is_ok_and(|same| same == resolved) => plain,
        _ => resolved,
    }
}

/// The organization that signed an open program, if Windows trusts the signature inside it.
/// `path` must name the same file.
///
/// Nothing is looked up online, so an offline computer works and no check waits for a server.
/// A certificate that this computer knows to be revoked is refused. One that was revoked
/// without this computer knowing is not noticed. A chain with a part that this computer does
/// not have is refused.
pub fn signer_organization(file: &File, path: &Path) -> Option<String> {
    match verified_signer(file, path, Revocation::Known) {
        Ok(organization) => organization,
        Err(error) if revocation_is_unknown(error) => {
            verified_signer(file, path, Revocation::Ignored).ok()?
        }
        Err(_) => None,
    }
}

/// Whether a verification failed only because this computer knows nothing about revocation.
/// Only then may revocation be ignored.
pub fn revocation_is_unknown(error: i32) -> bool {
    matches!(
        error,
        CERT_E_REVOCATION_FAILURE | CRYPT_E_NO_REVOCATION_CHECK | CRYPT_E_REVOCATION_OFFLINE
    )
}

enum Revocation {
    /// What earlier checks on this computer stored.
    Known,
    Ignored,
}

/// Releases what Windows allocated for a verification.
struct Verification(WINTRUST_DATA);

impl Drop for Verification {
    fn drop(&mut self) {
        self.0.dwStateAction = WTD_STATEACTION_CLOSE;
        self.act();
    }
}

impl Verification {
    fn act(&mut self) -> i32 {
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: The structure states its size, and its file and path outlive it. An invalid
        // window handle means that there is no user to ask.
        unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut self.0).cast()) }
    }
}

fn verified_signer(
    file: &File,
    path: &Path,
    revocation: Revocation,
) -> Result<Option<String>, i32> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: null_mut(),
    };
    let (checks, flags) = match revocation {
        Revocation::Known => (
            WTD_REVOKE_WHOLECHAIN,
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ),
        Revocation::Ignored => (WTD_REVOKE_NONE, WTD_REVOCATION_CHECK_NONE),
    };
    let mut verification = Verification(WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: checks,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut subject,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: flags | WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    });
    match verification.act() {
        0 => {}
        error => return Err(error),
    }
    // SAFETY: The state is open until `verification` is dropped, and it owns everything that
    // these calls return. Each result is checked before it is used.
    unsafe {
        let state = WTHelperProvDataFromStateData(verification.0.hWVTStateData);
        if state.is_null() {
            return Ok(None);
        }
        let signer = WTHelperGetProvSignerFromChain(state, 0, 0, 0);
        if signer.is_null() {
            return Ok(None);
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0);
        if certificate.is_null() || (*certificate).pCert.is_null() {
            return Ok(None);
        }
        Ok(organization(&*(*certificate).pCert))
    }
}

/// The organization in the subject of a certificate, if there is exactly one.
fn organization(certificate: &CERT_CONTEXT) -> Option<String> {
    const ORGANIZATION: &CStr = c"2.5.4.10";
    // SAFETY: A certificate context always has its decoded information.
    let subject = unsafe { (*certificate.pCertInfo).Subject };
    let decode = |target: *mut u64, size: &mut u32| {
        // SAFETY: The encoded name is live, and `size` is the size of `target` in bytes. A null
        // target asks for the size.
        unsafe {
            CryptDecodeObject(
                X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
                X509_UNICODE_NAME,
                subject.pbData,
                subject.cbData,
                0,
                target.cast(),
                size,
            ) != 0
        }
    };
    let mut size = 0;
    if !decode(null_mut(), &mut size) || (size as usize) < size_of::<CERT_NAME_INFO>() {
        return None;
    }
    // Aligned for the structure at its start.
    let mut decoded = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
    if !decode(decoded.as_mut_ptr(), &mut size) {
        return None;
    }
    let mut found = vec![];
    // SAFETY: Windows filled the buffer with a name whose pointers stay inside it. The counts
    // belong to those pointers, and values are UTF-16 with their size in bytes.
    unsafe {
        let name = &*decoded.as_ptr().cast::<CERT_NAME_INFO>();
        for group in 0..name.cRDN as usize {
            let group = &*name.rgRDN.add(group);
            for attribute in 0..group.cRDNAttr as usize {
                let attribute = &*group.rgRDNAttr.add(attribute);
                if CStr::from_ptr(attribute.pszObjId.cast()) == ORGANIZATION {
                    let length = attribute.Value.cbData as usize / size_of::<u16>();
                    let kind = attribute.dwValueType & CERT_RDN_TYPE_MASK;
                    // An encoded blob is not text.
                    if kind == CERT_RDN_ENCODED_BLOB as u32
                        || attribute.Value.pbData.is_null()
                        || length == 0
                    {
                        return None;
                    }
                    let value =
                        std::slice::from_raw_parts(attribute.Value.pbData.cast::<u16>(), length);
                    found.push(String::from_utf16(value).ok()?);
                }
            }
        }
    }
    match found.len() {
        1 => found.pop(),
        _ => None,
    }
}
