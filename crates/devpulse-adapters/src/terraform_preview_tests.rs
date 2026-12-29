use super::*;

const VERSION: &str = r#"{"type":"version","ui":"1.0"}"#;
const EMPTY: &str =
    r#"{"type":"change_summary","changes":{"operation":"plan","add":0,"change":0,"remove":0}}"#;
const CHANGE: &str = r#"{"type":"change_summary","changes":{"operation":"plan","add":4,"change":3,"remove":2,"import":1},"@message":"never persist this diagnostic"}"#;

#[test]
fn extracts_only_typed_counts_and_treats_exit_two_as_success() {
    let output = format!(
        "{VERSION}\r\n{{\"type\":\"diagnostic\",\"untrusted\":\"fixture token\"}}\r\n{CHANGE}\r\n{{\"type\":\"outputs\",\"outputs\":{{\"secret\":{{\"value\":\"fixture value\"}}}}}}\r\n"
    );
    let run = summarize(2, output.as_bytes());
    assert_eq!(run.outcome, TerraformOutcome::Changes);
    let counts = run.counts.unwrap();
    assert_eq!(
        (counts.add, counts.change, counts.remove, counts.import),
        (4, 3, 2, 1)
    );
    let run = summarize(2, format!("{VERSION}\n{EMPTY}\n").as_bytes());
    assert_eq!(run.outcome, TerraformOutcome::Changes);
    assert_eq!(run.counts.unwrap().import, 0);
}

#[test]
fn rejects_inconsistent_exit_zero_or_ambiguous_summaries() {
    for (code, stdout) in [
        (0, format!("{VERSION}\n{CHANGE}")),
        (2, format!("{VERSION}\n{EMPTY}\n{CHANGE}")),
        (2, format!("{VERSION}\n")),
        (
            2,
            format!("{VERSION}\n{}\n", CHANGE.replace("\"plan\"", "\"apply\"")),
        ),
        (
            2,
            format!("{VERSION}\n{}\n", CHANGE.replace("\"add\":4", "\"add\":-4")),
        ),
        (
            2,
            format!(
                "{VERSION}\n{}\n",
                CHANGE.replace("\"add\":4", "\"add\":4294967296")
            ),
        ),
        (
            2,
            format!("{{\"type\":\"version\",\"ui\":\"2.0\"}}\n{CHANGE}"),
        ),
        (2, format!("{VERSION}\nnot json\n{CHANGE}")),
    ] {
        let run = summarize(code, stdout.as_bytes());
        assert_eq!(run.outcome, TerraformOutcome::InvalidOutput);
        assert!(run.counts.is_none());
    }
    let run = summarize(0, format!("{VERSION}\n{EMPTY}").as_bytes());
    assert_eq!(run.outcome, TerraformOutcome::NoChanges);
    assert!(run.counts.is_some());
    let run = summarize(1, format!("{VERSION}\n{CHANGE}").as_bytes());
    assert_eq!(run.outcome, TerraformOutcome::Failed);
    assert!(run.counts.is_none());
}

#[test]
fn strips_argument_injection_and_logging_controls_case_insensitively() {
    for key in [
        "TF_CLI_ARGS",
        "Tf_Cli_Args_plan",
        "TF_LOG",
        "tf_log_path",
        "TF_LOG_CORE",
        "TF_REATTACH_PROVIDERS",
        "tf_workspace",
        "TF_DATA_DIR",
        "TF_CLOUD_HOSTNAME",
        "Tf_In_Automation",
        "TF_INPUT",
        "checkpoint_disable",
    ] {
        assert!(!inherit_key(key), "{key}");
    }
    for key in [
        "PATH",
        "HOME",
        "AWS_PROFILE",
        "TF_VAR_example",
        "TF_CLI_CONFIG_FILE",
    ] {
        assert!(inherit_key(key), "{key}");
    }
}

#[test]
fn cached_cloud_legacy_remote_or_invalid_metadata_is_blocked() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    assert!(supported_backend(&root));
    std::fs::create_dir(root.join(".terraform")).unwrap();
    assert!(supported_backend(&root));
    let metadata = root.join(".terraform").join("terraform.tfstate");
    for state in [
        r#"{"version":3,"backend":{"type":"local","config":{"ignored":"fixture credential"}}}"#,
        r#"{"version":3,"backend":{"type":"s3"}}"#,
        r#"{"version":3}"#,
    ] {
        std::fs::write(&metadata, state).unwrap();
        assert!(supported_backend(&root));
    }
    for state in [
        r#"{"version":3,"backend":{"type":"remote"}}"#,
        r#"{"version":3,"backend":{"type":"cloud"}}"#,
        r#"{"version":3,"backend":{"type":"unsupported"}}"#,
        r#"{"version":3,"state_store":{"type":"custom"}}"#,
        r#"{"version":3,"backend":{}}"#,
        r#"{"version":100}"#,
        r#"{}"#,
        "invalid",
    ] {
        std::fs::write(&metadata, state).unwrap();
        assert!(!supported_backend(&root));
    }
    std::fs::write(&metadata, vec![b' '; BACKEND_LIMIT as usize + 1]).unwrap();
    assert!(!supported_backend(&root));
}

#[test]
fn linked_backend_metadata_is_blocked() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir(root.join(".terraform")).unwrap();
    let metadata = root.join(".terraform").join("terraform.tfstate");
    let linked = root.join("linked");
    std::fs::write(&linked, r#"{"version":3}"#).unwrap();
    std::fs::hard_link(linked, metadata).unwrap();
    assert!(!supported_backend(&root));
}

#[cfg(windows)]
fn native_fixture() -> std::path::PathBuf {
    // Use a system executable rather than nesting the Rust test harness in the job.
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(windows)]
#[test]
fn native_capture_preserves_exit_status_discards_stderr_and_caps_stdout() {
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };

    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let app = native_fixture();
    let cancelled = AtomicBool::new(false);
    // Only bounds a broken fixture: PowerShell can start slowly on a cold CI runner.
    let deadline = || Instant::now() + Duration::from_secs(60);
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "if($env:TF_IN_AUTOMATION -ne '1' -or $env:TF_INPUT -ne '0' -or $env:CHECKPOINT_DISABLE -ne '1'){exit 7}; [Console]::Error.WriteLine('fixture error stream token'); [Console]::WriteLine('fixture stdout marker'); exit 2",
    ];
    let run = windows::capture(&app, &root, &args, deadline(), &cancelled, 4096).unwrap();
    assert_eq!(run.code, 2);
    let stdout = std::str::from_utf8(&run.stdout).unwrap();
    assert!(stdout.contains("fixture stdout marker"));
    assert!(!stdout.contains("fixture error stream token"));
    let flood = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::WriteLine(('X' * 65536))",
    ];
    let bounded = windows::capture(&app, &root, &flood, deadline(), &cancelled, 4096);
    assert_eq!(bounded.err(), Some(TerraformOutcome::InvalidOutput));
}

#[cfg(windows)]
#[test]
fn native_deadline_stops_a_running_process() {
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };

    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Start-Sleep -Seconds 60",
    ];
    let started = Instant::now();
    let run = windows::capture(
        &native_fixture(),
        &root,
        &args,
        started + Duration::from_secs(1),
        &AtomicBool::new(false),
        4096,
    );
    assert_eq!(run.err(), Some(TerraformOutcome::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[cfg(windows)]
#[test]
fn native_stop_terminates_descendants() {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let app = native_fixture();
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "$child = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 120' -WindowStyle Hidden -PassThru; Set-Content -LiteralPath fixture-pid -Value $child.Id -Encoding ascii; Wait-Process -Id $child.Id",
    ];
    let cancelled = AtomicBool::new(false);
    let (run, child) = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            // Only bounds a broken fixture: the test stops the run once the child is alive.
            let deadline = Instant::now() + Duration::from_secs(60);
            windows::capture(&app, &root, &args, deadline, &cancelled, 4096)
        });
        // PowerShell can take several seconds to start on a cold CI runner.
        let mut child = None;
        while child.is_none() && !worker.is_finished() {
            thread::sleep(Duration::from_millis(20));
            // The file can exist before its content does, so only a full line counts.
            child = std::fs::read_to_string(root.join("fixture-pid"))
                .ok()
                .filter(|text| text.ends_with('\n'))
                .and_then(|text| text.trim().parse().ok())
                .map(|pid| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })
                .filter(|handle| !handle.is_null())
                .map(|handle| unsafe { OwnedHandle::from_raw_handle(handle) })
                .filter(|handle| {
                    WAIT_TIMEOUT == unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) }
                });
        }
        cancelled.store(true, Ordering::Release);
        (worker.join().unwrap(), child)
    });
    let child = child.expect("the fixture never started its child process");
    assert_eq!(run.err(), Some(TerraformOutcome::TimedOut));
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 2_000) },
        WAIT_OBJECT_0
    );
}
