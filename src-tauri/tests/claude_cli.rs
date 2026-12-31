#![cfg(windows)]

use std::{
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::{Duration, Instant},
};

use devpulse_desktop::claude_cli::{
    CheckedCli, Checks, ClaudeReadiness, Lookup, ReadinessState, VERIFIED_VERSIONS, Variables,
    child_environment, find, revocation_is_unknown, signer_organization, verify,
};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::{
    CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOCATION_FAILURE, CERT_E_REVOKED,
    CERT_E_UNTRUSTEDROOT, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE, CRYPT_E_REVOKED,
    TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE,
};

/// Generous, so a slow machine does not fail a test that is not about time.
const LIMIT: Duration = Duration::from_secs(30);
const VERIFIED_OUTPUT: &str = "2.1.350 (Claude Code)\n";
const SIGNED_IN: &str = r#"{
    "loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty",
    "email": "someone@example.com", "orgName": "Example Private Org", "subscriptionType": "max"
}"#;

/// Answers from files beside itself, because it gets no variable of the test. Each start adds
/// a line to `runs.txt`: arguments, folder, bytes of standard input and variable names.
const STAND_IN: &str = r#"
use std::{env, fs, io::{Read, Write}};
fn main() {
    let folder = env::current_exe().unwrap().parent().unwrap().to_owned();
    let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
    let mut input = vec![];
    std::io::stdin().read_to_end(&mut input).unwrap();
    let names = env::vars_os().map(|(name, _)| name.into_string().unwrap()).collect::<Vec<_>>();
    let line = format!("{args}|{}|{}|{}\n", env::current_dir().unwrap().display(), input.len(), names.join(","));
    fs::OpenOptions::new().create(true).append(true).open(folder.join("runs.txt")).unwrap()
        .write_all(line.as_bytes()).unwrap();
    let reply = if args == "--version" { "version.txt" } else { "auth.txt" };
    let reply = fs::read_to_string(folder.join(reply)).unwrap();
    match reply.as_str() {
        "hang" => std::thread::sleep(std::time::Duration::from_secs(120)),
        "flood" => while std::io::stdout().write_all(&[b'x'; 4096]).is_ok() {},
        _ => {
            print!("{reply}");
            std::process::exit(fs::read_to_string(folder.join("code.txt")).map_or(0, |code| code.parse().unwrap()));
        }
    }
}
"#;

static STAND_IN_PROGRAM: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("stand_in.rs");
    let program = folder.path().join("stand_in.exe");
    fs::write(&source, STAND_IN).unwrap();
    let built = Command::new("rustc")
        .args(["--edition", "2024", "-o"])
        .args([&program, &source])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::read(program).unwrap()
});

/// A computer with an empty home folder, a program folder and a project. The names have
/// spaces and characters outside ASCII.
struct Machine {
    _folder: TempDir,
    root: PathBuf,
    lookup: Lookup,
}

impl Machine {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        // Without the short names that a temporary folder can have.
        let root = plain(&folder.path().canonicalize().unwrap()).join("Año nuevo 日本");
        for name in ["home", "programs", "project", "data"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let env = vec![
            ("SystemRoot".into(), std::env::var_os("SystemRoot").unwrap()),
            ("USERPROFILE".into(), root.join("home").into()),
            ("PATH".into(), root.join("programs").into()),
        ];
        let lookup = Lookup {
            env,
            project_roots: vec![root.join("project")],
            folder: root.join("data"),
        };
        Self {
            _folder: folder,
            root,
            lookup,
        }
    }

    /// With a stand-in that reports the verified version and a subscription.
    fn with_stand_in() -> (Self, PathBuf) {
        let machine = Self::new();
        let folder = machine.root.join("home").join(".local").join("bin");
        fs::create_dir_all(&folder).unwrap();
        let program = folder.join("claude.exe");
        fs::write(&program, &*STAND_IN_PROGRAM).unwrap();
        fs::write(folder.join("version.txt"), VERIFIED_OUTPUT).unwrap();
        fs::write(folder.join("auth.txt"), SIGNED_IN).unwrap();
        (machine, program)
    }

    fn set(&mut self, name: &str, value: impl Into<OsString>) {
        self.lookup.env.retain(|(existing, _)| existing != name);
        self.lookup.env.push((name.into(), value.into()));
    }

    fn find(&self) -> Result<PathBuf, ReadinessState> {
        find(&self.lookup.env, &self.lookup.project_roots)
    }
}

fn plain(path: &Path) -> PathBuf {
    path.to_str().unwrap().trim_start_matches(r"\\?\").into()
}

fn trusting() -> Checks {
    Checks::stand_in(|_, _| true, LIMIT)
}

fn refused(result: Result<CheckedCli, ReadinessState>) -> ReadinessState {
    result.err().expect("the program is refused")
}

fn value(env: &Variables, name: &str) -> Option<OsString> {
    let mut found = env.iter().filter(|(existing, _)| existing == name);
    let value = found.next().map(|(_, value)| value.clone());
    assert!(found.next().is_none(), "{name} appears twice");
    value
}

fn runs(program: &Path) -> Vec<String> {
    let runs = fs::read_to_string(program.with_file_name("runs.txt")).unwrap_or_default();
    runs.lines().map(Into::into).collect()
}

/// The same folder, written in the ways that Windows accepts.
fn spellings(folder: &Path) -> Vec<PathBuf> {
    let text = folder.to_str().unwrap();
    vec![
        folder.into(),
        text.to_uppercase().into(),
        text.to_lowercase().into(),
        format!(r"{text}\").into(),
        format!(r"\\?\{text}").into(),
        folder.join("..").join(folder.file_name().unwrap()),
    ]
}

// Finding

#[test]
fn the_user_folder_comes_before_path() {
    let machine = Machine::new();
    let own = machine.root.join("home").join(".local").join("bin");
    let on_path = machine.root.join("programs").join("claude.exe");
    assert_eq!(machine.find(), Err(ReadinessState::NotInstalled));

    fs::write(&on_path, "x").unwrap();
    assert_eq!(machine.find(), Ok(on_path));

    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("claude.exe"), "x").unwrap();
    assert_eq!(machine.find(), Ok(own.join("claude.exe")));
}

#[test]
fn variable_names_are_compared_without_case() {
    let mut machine = Machine::new();
    let program = machine.root.join("programs").join("claude.exe");
    fs::write(&program, "x").unwrap();
    machine.lookup.env.retain(|(name, _)| name != "PATH");
    machine.set("Path", machine.root.join("programs"));
    assert_eq!(machine.find(), Ok(program));
}

#[tokio::test]
async fn only_a_native_executable_is_accepted() {
    for name in ["claude.cmd", "claude.bat", "claude.ps1"] {
        let machine = Machine::new();
        let script = machine.root.join("programs").join(name);
        fs::write(&script, "x").unwrap();
        assert_eq!(
            machine.find(),
            Err(ReadinessState::UnsupportedInstall),
            "{name}"
        );
        let checked = verify(&script, &machine.lookup).await;
        assert_eq!(
            refused(checked),
            ReadinessState::UnsupportedInstall,
            "{name}"
        );
    }
}

#[tokio::test]
async fn an_executable_inside_a_project_is_ignored() {
    let mut machine = Machine::new();
    let project = machine.root.join("project");
    let tools = project.join("tools");
    fs::create_dir(&tools).unwrap();
    fs::write(tools.join("claude.exe"), "x").unwrap();
    fs::write(tools.join("claude.cmd"), "x").unwrap();

    machine.lookup.project_roots = vec![];
    machine.set("PATH", &tools);
    assert_eq!(machine.find(), Ok(tools.join("claude.exe")), "control");

    for root in spellings(&project) {
        for entry in spellings(&tools) {
            machine.lookup.project_roots = vec![root.clone()];
            machine.set("PATH", &entry);
            let message = format!("{} in {}", entry.display(), root.display());
            assert_eq!(
                machine.find(),
                Err(ReadinessState::NotInstalled),
                "{message}"
            );
            let program = entry.join("claude.exe");
            let checked = trusting().verify(&program, &machine.lookup).await;
            assert_eq!(refused(checked), ReadinessState::NotInstalled, "{message}");
        }
    }

    // A folder whose name only starts like the project's is not in it.
    let sibling = machine.root.join("project two");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("claude.exe"), "x").unwrap();
    machine.set("PATH", &sibling);
    assert_eq!(machine.find(), Ok(sibling.join("claude.exe")));
}

#[test]
fn a_link_does_not_hide_a_project() {
    let mut machine = Machine::new();
    let project = machine.root.join("project");
    let link = machine.root.join("link");
    fs::write(project.join("claude.exe"), "x").unwrap();
    junction(&link, &project);
    machine.set("PATH", &link);
    assert_eq!(machine.find(), Err(ReadinessState::NotInstalled));

    // The project can be the one that is reached through a link.
    machine.lookup.project_roots = vec![link];
    machine.set("PATH", &project);
    assert_eq!(machine.find(), Err(ReadinessState::NotInstalled));
}

#[test]
fn relative_and_network_paths_are_ignored() {
    // On the drive of the current folder, so that the relative forms really lead there.
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let folder = plain(&folder.path().canonicalize().unwrap());
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("claude.exe"), "x").unwrap();
    let mut machine = Machine::new();
    machine.set("PATH", &folder);
    assert_eq!(machine.find(), Ok(folder.join("claude.exe")), "control");

    let text = folder.to_str().unwrap();
    let (drive, rooted) = text.split_at(2);
    let up = r"..\".repeat(std::env::current_dir().unwrap().components().count());
    let relative = format!("{up}{}", rooted.trim_start_matches('\\'));
    let network = format!(r"\\localhost\{}${rooted}", &drive[..1]);
    for entry in [&relative, rooted] {
        assert!(Path::new(entry).join("claude.exe").is_file(), "{entry}");
    }
    for entry in [&relative, rooted, &network] {
        machine.set("PATH", entry);
        assert_eq!(machine.find(), Err(ReadinessState::NotInstalled), "{entry}");
    }
    fs::remove_dir_all(folder).unwrap();
}

fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success());
}

// The signature

#[tokio::test]
async fn an_unsigned_program_is_refused() {
    let machine = Machine::new();
    let program = machine.root.join("programs").join("claude.exe");
    fs::copy(env!("CARGO_BIN_EXE_devpulse-mcp"), &program).unwrap();
    assert_eq!(
        refused(verify(&program, &machine.lookup).await),
        ReadinessState::UntrustedExecutable
    );
}

#[tokio::test]
async fn an_untrusted_program_is_never_started() {
    let (machine, program) = Machine::with_stand_in();
    assert_eq!(
        refused(verify(&program, &machine.lookup).await),
        ReadinessState::UntrustedExecutable
    );
    let readiness = Checks::stand_in(|_, _| false, LIMIT)
        .readiness(&machine.lookup)
        .await;
    assert_eq!(readiness.state, ReadinessState::UntrustedExecutable);
    assert_eq!(runs(&program), Vec::<String>::new());
}

#[tokio::test]
async fn a_program_signed_by_someone_else_is_refused() {
    let machine = Machine::new();
    let program = machine.root.join("programs").join("claude.exe");
    let mut content = signed_by_microsoft();
    fs::write(&program, &content).unwrap();
    let signer = |path: &Path| signer_organization(&File::open(path).unwrap(), path);
    assert_eq!(signer(&program).as_deref(), Some("Microsoft Corporation"));
    assert_eq!(
        refused(verify(&program, &machine.lookup).await),
        ReadinessState::UntrustedExecutable
    );

    let middle = content.len() / 2;
    content[middle] ^= 1;
    fs::write(&program, &content).unwrap();
    assert_eq!(signer(&program), None, "one changed bit");
}

/// Unlike most Windows files, this one carries its signature with it.
fn signed_by_microsoft() -> Vec<u8> {
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    fs::read(windows.join("System32").join("ntdll.dll")).unwrap()
}

#[test]
fn the_open_file_is_checked_and_not_its_path() {
    let folder = tempfile::tempdir().unwrap();
    let signed = folder.path().join("signed.exe");
    let unsigned = folder.path().join("unsigned.exe");
    fs::write(&signed, signed_by_microsoft()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_devpulse-mcp"), &unsigned).unwrap();
    let signer = |open: &Path, named: &Path| signer_organization(&File::open(open).unwrap(), named);
    assert_eq!(signer(&unsigned, &signed), None);
    assert_eq!(
        signer(&signed, &unsigned).as_deref(),
        Some("Microsoft Corporation")
    );
}

#[test]
fn revocation_is_ignored_only_when_nothing_is_known_about_it() {
    for error in [
        CERT_E_REVOCATION_FAILURE,
        CRYPT_E_NO_REVOCATION_CHECK,
        CRYPT_E_REVOCATION_OFFLINE,
    ] {
        assert!(revocation_is_unknown(error), "{error:#x}");
    }
    for error in [
        0,
        CERT_E_REVOKED,
        CRYPT_E_REVOKED,
        CERT_E_EXPIRED,
        CERT_E_CHAINING,
        CERT_E_UNTRUSTEDROOT,
        TRUST_E_NOSIGNATURE,
        TRUST_E_BAD_DIGEST,
    ] {
        assert!(!revocation_is_unknown(error), "{error:#x}");
    }
}

/// Only reads the file. It is never started here.
#[test]
fn the_installed_program_is_signed_by_anthropic() {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    let program = home.join(".local").join("bin").join("claude.exe");
    let Ok(file) = File::open(&program) else {
        println!("skipped: Claude Code is not installed here");
        return;
    };
    assert_eq!(
        signer_organization(&file, &program).as_deref(),
        Some("Anthropic, PBC")
    );
}

#[tokio::test]
async fn the_file_cannot_be_replaced_between_check_and_launch() {
    let (machine, program) = Machine::with_stand_in();
    let checked = trusting().verify(&program, &machine.lookup).await;
    let checked = checked.ok().unwrap();
    assert_eq!(checked.path, program);
    assert_eq!(checked.version, "2.1.350");

    let moved = program.with_file_name("moved.exe");
    let folder = program.parent().unwrap();
    assert!(File::options().write(true).open(&program).is_err());
    assert!(fs::remove_file(&program).is_err());
    assert!(fs::rename(&program, &moved).is_err());
    assert!(fs::rename(folder, folder.with_file_name("moved")).is_err());

    let started = Command::new(&checked.path).arg("--version").output();
    assert_eq!(started.unwrap().stdout, VERIFIED_OUTPUT.as_bytes());

    drop(checked);
    fs::rename(&program, &moved).unwrap();
}

#[tokio::test]
async fn the_program_behind_a_link_is_the_one_that_runs() {
    let (mut machine, program) = Machine::with_stand_in();
    let link = machine.root.join("link");
    junction(&link, program.parent().unwrap());
    machine.set("USERPROFILE", machine.root.join("nobody"));
    machine.set("PATH", &link);
    assert_eq!(machine.find(), Ok(program.clone()));

    let checked = trusting()
        .verify(&link.join("claude.exe"), &machine.lookup)
        .await;
    assert_eq!(checked.ok().unwrap().path, program);
}

// The version

#[tokio::test]
async fn a_new_version_is_refused() {
    let (machine, program) = Machine::with_stand_in();
    let version = program.with_file_name("version.txt");
    for (output, reported) in [
        ("2.1.351 (Claude Code)\n", "2.1.351"),
        ("2.1.359 (Claude Code)\n", "2.1.359"),
        ("2.1.3500 (Claude Code)\n", "2.1.3500"),
        ("2.1.350-beta.1 (Claude Code)\n", "2.1.350-beta.1"),
    ] {
        fs::write(&version, output).unwrap();
        assert_eq!(
            refused(trusting().verify(&program, &machine.lookup).await),
            ReadinessState::VersionNotVerified
        );
        let readiness = trusting().readiness(&machine.lookup).await;
        assert_eq!(readiness.state, ReadinessState::VersionNotVerified);
        assert_eq!(readiness.version.as_deref(), Some(reported));
        assert_eq!(readiness.verified_version, "2.1.350, 2.1.358");
    }
    assert!(
        runs(&program)
            .iter()
            .all(|run| run.starts_with("--version|"))
    );
}

#[tokio::test]
async fn unexpected_version_output_is_never_repeated() {
    let (machine, program) = Machine::with_stand_in();
    let version = program.with_file_name("version.txt");
    for output in ["", "someone@example.com", "Error: someone@example.com"] {
        fs::write(&version, output).unwrap();
        let readiness = trusting().readiness(&machine.lookup).await;
        assert_eq!(readiness.state, ReadinessState::CheckFailed);
        assert_eq!(readiness.version, None);
    }
    fs::write(&version, VERIFIED_OUTPUT).unwrap();
    fs::write(program.with_file_name("code.txt"), "1").unwrap();
    assert_eq!(
        refused(trusting().verify(&program, &machine.lookup).await),
        ReadinessState::CheckFailed
    );
}

#[tokio::test]
async fn a_program_that_hangs_or_floods_is_ended() {
    let (machine, program) = Machine::with_stand_in();
    for (behavior, limit) in [("hang", Duration::from_secs(2)), ("flood", LIMIT)] {
        fs::write(program.with_file_name("version.txt"), behavior).unwrap();
        let started = Instant::now();
        let checked = Checks::stand_in(|_, _| true, limit)
            .verify(&program, &machine.lookup)
            .await;
        assert_eq!(refused(checked), ReadinessState::CheckFailed, "{behavior}");
        assert!(started.elapsed() < Duration::from_secs(20), "{behavior}");
        assert_eq!(runs(&program).len(), 1, "{behavior}");
        fs::remove_file(program.with_file_name("runs.txt")).unwrap();
        // Windows does not open a running program for writing.
        let deadline = Instant::now() + LIMIT;
        while File::options().write(true).open(&program).is_err() {
            assert!(Instant::now() < deadline, "{behavior}: still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

// The sign-in

async fn signed_in_as(auth: &str) -> ClaudeReadiness {
    let (machine, program) = Machine::with_stand_in();
    fs::write(program.with_file_name("auth.txt"), auth).unwrap();
    trusting().readiness(&machine.lookup).await
}

#[tokio::test]
async fn a_subscription_is_ready() {
    let (machine, program) = Machine::with_stand_in();
    let checks = trusting();
    let expected = ClaudeReadiness {
        state: ReadinessState::Ready,
        version: Some("2.1.350".into()),
        verified_version: "2.1.350, 2.1.358".into(),
        not_passed_on: vec![],
    };
    assert_eq!(checks.readiness(&machine.lookup).await, expected);
    // The sign-in is asked every time.
    fs::write(program.with_file_name("auth.txt"), r#"{"loggedIn":false}"#).unwrap();
    let signed_out = checks.readiness(&machine.lookup).await;
    assert_eq!(signed_out.state, ReadinessState::NotSignedIn);

    let checked = checks.verify(&program, &machine.lookup).await.ok().unwrap();
    let mut allowed = child_environment(&machine.lookup.env, &checked)
        .into_iter()
        .map(|(name, _)| name.into_string().unwrap().to_uppercase())
        .collect::<Vec<_>>();
    allowed.sort();
    let runs = runs(&program);
    assert_eq!(runs.len(), 5);
    for (run, arguments) in runs.iter().zip(["--version", "auth status"].iter().cycle()) {
        let parts = run.split('|').collect::<Vec<_>>();
        assert_eq!(parts[0], *arguments);
        assert_eq!(Path::new(parts[1]), machine.root.join("data"));
        assert_eq!(parts[2], "0", "standard input is empty");
        let mut names = parts[3]
            .split(',')
            .map(str::to_uppercase)
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, allowed);
    }
}

#[tokio::test]
async fn account_details_never_leave_the_check() {
    let broken = SIGNED_IN.replace("true", r#""someone@example.com""#);
    let cut = &SIGNED_IN[..SIGNED_IN.len() - 2];
    for (auth, state) in [
        (SIGNED_IN, ReadinessState::Ready),
        (&broken, ReadinessState::CheckFailed),
        (cut, ReadinessState::CheckFailed),
    ] {
        let readiness = signed_in_as(auth).await;
        assert_eq!(readiness.state, state);
        let shown = format!(
            "{readiness:?} {}",
            serde_json::to_string(&readiness).unwrap()
        );
        for private in [
            "someone",
            "example.com",
            "Example Private Org",
            "max",
            "claude.exe",
        ] {
            assert!(!shown.contains(private), "{private}");
        }
    }
}

#[tokio::test]
async fn an_api_key_login_is_not_used() {
    for auth in [
        r#"{"loggedIn":true,"authMethod":"api_key","apiProvider":"firstParty"}"#,
        r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"bedrock"}"#,
        r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
        r#"{"loggedIn":true}"#,
    ] {
        let readiness = signed_in_as(auth).await;
        assert_eq!(readiness.state, ReadinessState::UnsupportedSignIn, "{auth}");
    }
}

#[tokio::test]
async fn a_missing_login_is_reported_with_either_exit_code() {
    let (machine, program) = Machine::with_stand_in();
    let auth = r#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#;
    fs::write(program.with_file_name("auth.txt"), auth).unwrap();
    let readiness = trusting().readiness(&machine.lookup).await;
    assert_eq!(readiness.state, ReadinessState::NotSignedIn);
    assert_eq!(readiness.version.as_deref(), Some("2.1.350"));
}

#[test]
fn readiness_is_serialized_for_the_window() {
    let readiness = ClaudeReadiness {
        state: ReadinessState::UnsupportedSignIn,
        version: None,
        verified_version: VERIFIED_VERSIONS[0].into(),
        not_passed_on: vec!["HTTPS_PROXY".into()],
    };
    assert_eq!(
        serde_json::to_value(readiness).unwrap(),
        serde_json::json!({
            "state": "unsupported_sign_in", "version": null, "verified_version": "2.1.350",
            "not_passed_on": ["HTTPS_PROXY"]
        })
    );
}

// The environment

async fn environment(machine: &Machine, program: &Path) -> Variables {
    let checked = trusting().verify(program, &machine.lookup).await;
    child_environment(&machine.lookup.env, &checked.ok().unwrap())
}

#[tokio::test]
async fn the_environment_is_an_allowlist() {
    let (mut machine, program) = Machine::with_stand_in();
    let system = PathBuf::from(value(&machine.lookup.env, "SystemRoot").unwrap());
    let git = machine.root.join("programs");
    fs::write(git.join("git.exe"), "x").unwrap();
    let copied = [
        ("SystemDrive", "C:"),
        ("windir", r"C:\Windows"),
        ("TEMP", r"C:\Temp folder"),
        ("TMP", r"C:\Temp folder"),
        ("HOMEDRIVE", "C:"),
        ("HOMEPATH", r"\Users\Ñandú"),
        ("APPDATA", r"C:\Users\Ñandú\AppData\Roaming"),
        ("LOCALAPPDATA", r"C:\Users\Ñandú\AppData\Local"),
    ];
    for (name, value) in copied {
        // Windows does not distinguish case in names.
        machine.set(&name.to_uppercase(), value);
    }
    for name in [
        "ANTHROPIC_API_KEY",
        "anthropic_api_key",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_RESUME_INTERRUPTED_TURN",
        "NODE_OPTIONS",
        "AWS_SECRET_ACCESS_KEY",
        "GIT_CONFIG_VALUE_0",
        "disable_autoupdater",
        "SOMETHING_NEW",
        "HTTPS_PROXY",
        "http_proxy",
        "No_Proxy",
        "NODE_EXTRA_CA_CERTS",
    ] {
        machine.set(name, "planted");
    }

    let env = environment(&machine, &program).await;

    let system32 = system.join("System32");
    let folders = [system32.clone(), system.clone(), system32.join("Wbem"), git];
    let mut expected: Variables = copied
        .map(|(name, value)| (name.into(), value.into()))
        .into();
    expected.extend([
        ("SystemRoot".into(), system.into()),
        ("USERPROFILE".into(), machine.root.join("home").into()),
        ("PATH".into(), std::env::join_paths(folders).unwrap()),
        ("DISABLE_AUTOUPDATER".into(), "1".into()),
        ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS".into(), "1".into()),
        (
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        ),
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ("NoDefaultCurrentDirectoryInExePath".into(), "1".into()),
    ]);
    let sorted = |mut env: Variables| {
        env.sort();
        env
    };
    assert_eq!(sorted(env), sorted(expected));
}

#[tokio::test]
async fn network_settings_are_named_but_never_shown_or_passed_on() {
    let (mut machine, program) = Machine::with_stand_in();
    machine.set(
        "https_proxy",
        "http://someone:hunter2@proxy.example.com:8080",
    );
    machine.set("HTTP_PROXY", "");
    machine.set("NO_PROXY", "intranet.example.com");
    machine.set("Node_Extra_CA_Certs", r"C:\certificates\example.com.pem");
    let named = ["HTTPS_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS"];

    let ready = trusting().readiness(&machine.lookup).await;
    fs::write(
        program.with_file_name("version.txt"),
        "2.1.351 (Claude Code)",
    )
    .unwrap();
    let unverified = trusting().readiness(&machine.lookup).await;
    let env = environment_of_checks(&program);
    fs::remove_file(&program).unwrap();
    let missing = trusting().readiness(&machine.lookup).await;

    for (readiness, state) in [
        (ready, ReadinessState::Ready),
        (unverified, ReadinessState::VersionNotVerified),
        (missing, ReadinessState::NotInstalled),
    ] {
        assert_eq!(readiness.state, state);
        assert_eq!(readiness.not_passed_on, named, "{state:?}");
        let json = serde_json::to_string(&readiness).unwrap();
        let shown = format!("{readiness:?} {json}");
        for private in ["someone", "hunter2", "example.com", "8080", "certificates"] {
            assert!(!shown.contains(private), "{private}");
        }
    }
    for name in named {
        assert!(!env.contains(&name.to_string()), "{name}");
    }
}

/// The names of all variables that any check gave to the program, in capital letters.
fn environment_of_checks(program: &Path) -> Vec<String> {
    let runs = runs(program);
    assert!(!runs.is_empty());
    let names = runs
        .iter()
        .flat_map(|run| run.rsplit('|').next().unwrap().split(','));
    names.map(str::to_uppercase).collect()
}

#[tokio::test]
async fn git_is_never_taken_from_a_project() {
    let (mut machine, program) = Machine::with_stand_in();
    let project = machine.root.join("project");
    let own = machine.root.join("programs");
    let link = machine.root.join("link");
    junction(&link, &project);
    fs::write(project.join("git.exe"), "x").unwrap();
    let folders = |env: &Variables| {
        let path = value(env, "PATH").unwrap();
        std::env::split_paths(&path).collect::<Vec<_>>()
    };

    let mut entries = spellings(&project);
    entries.extend([link, "relative".into(), r"\\server\share".into()]);
    machine.set("PATH", std::env::join_paths(&entries).unwrap());
    let env = environment(&machine, &program).await;
    assert_eq!(folders(&env).len(), 3, "only the system folders");

    fs::write(own.join("git.exe"), "x").unwrap();
    entries.push(own.clone());
    machine.set("PATH", std::env::join_paths(&entries).unwrap());
    let env = environment(&machine, &program).await;
    assert_eq!(folders(&env)[3..], [own]);
}

#[tokio::test]
async fn an_unusable_configuration_folder_is_refused_before_anything_runs() {
    let (mut machine, program) = Machine::with_stand_in();
    let project = machine.root.join("project");
    let inside = project.join("config");
    let link = machine.root.join("link");
    let file = machine.root.join("file");
    fs::create_dir(&inside).unwrap();
    fs::write(&file, "x").unwrap();
    junction(&link, &inside);

    let mut unusable = spellings(&inside);
    unusable.extend([
        project,
        link,
        file,
        "relative".into(),
        r"\\localhost\share".into(),
        machine.root.join("missing"),
    ]);
    for folder in unusable {
        machine.set("claude_config_dir", &folder);
        assert_eq!(
            refused(trusting().verify(&program, &machine.lookup).await),
            ReadinessState::UnsupportedConfigFolder,
            "{folder:?}"
        );
        let readiness = trusting().readiness(&machine.lookup).await;
        assert_eq!(readiness.state, ReadinessState::UnsupportedConfigFolder);
    }
    assert_eq!(runs(&program), Vec::<String>::new());
}

#[tokio::test]
async fn an_empty_configuration_folder_is_not_set() {
    let (mut machine, program) = Machine::with_stand_in();
    machine.set("CLAUDE_CONFIG_DIR", "");
    let env = environment(&machine, &program).await;
    assert_eq!(value(&env, "CLAUDE_CONFIG_DIR"), None);
}

#[tokio::test]
async fn the_configuration_folder_stays_the_one_that_was_checked() {
    let (mut machine, program) = Machine::with_stand_in();
    let folder = machine.root.join("my config");
    let link = machine.root.join("link");
    fs::create_dir(&folder).unwrap();
    junction(&link, &folder);
    machine.set("CLAUDE_CONFIG_DIR", &link);
    let checked = trusting().verify(&program, &machine.lookup).await;
    let checked = checked.ok().unwrap();
    let passed = || {
        let env = child_environment(&machine.lookup.env, &checked);
        value(&env, "CLAUDE_CONFIG_DIR")
    };
    assert_eq!(passed(), Some(folder.clone().into()));

    // Leaving it out would select another sign-in.
    fs::remove_dir(&link).unwrap();
    fs::remove_dir(&folder).unwrap();
    assert_eq!(passed(), Some(folder.clone().into()));
    // A changed variable does not reach a program that was already checked.
    let env = child_environment(&vec![], &checked);
    assert_eq!(value(&env, "CLAUDE_CONFIG_DIR"), Some(folder.into()));
}
