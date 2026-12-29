#![cfg(windows)]

use std::{path::Path, time::Duration};

use devpulse_desktop::process_job::ProcessJob;
use tempfile::TempDir;
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const EXIT_LIMIT: Duration = Duration::from_secs(2);
/// Generous, so a slow machine does not fail a test that is not about speed.
const START_LIMIT: Duration = Duration::from_secs(30);

/// `stay` writes its file and keeps running, `parent` immediately starts a `stay` and waits
/// for it, and `mark` writes its file and ends.
const SCRIPT: &str = r#"
role = WScript.Arguments(0)
file = WScript.Arguments(1)
If role = "parent" Then
    command = """" & WScript.FullName & """ //B """ & WScript.ScriptFullName & """ stay """ & file & """"
    CreateObject("WScript.Shell").Run command, 0, True
Else
    CreateObject("Scripting.FileSystemObject").CreateTextFile(file).Close
    If role = "stay" Then WScript.Sleep 60000
End If
"#;

/// `wscript` has no console. A console program brings a `conhost.exe` into the job, which
/// would be counted with it.
fn program(folder: &TempDir, role: &str, file: &Path) -> Command {
    let script = folder.path().join("program.vbs");
    std::fs::write(&script, SCRIPT).unwrap();
    let mut command = Command::new("wscript.exe");
    // `//B` keeps a script error from opening a dialog.
    command.arg("//B").arg(script).arg(role).arg(file);
    command
}

/// Returns once the program that writes `file` has done so, so it is certainly running.
async fn written(file: &Path) {
    let appeared = async {
        while !file.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(START_LIMIT, appeared).await.unwrap();
}

async fn end(job: &ProcessJob, mut child: Child) {
    job.terminate();
    assert!(job.wait_empty(EXIT_LIMIT).await);
    timeout(EXIT_LIMIT, child.wait()).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_child_started_at_once_belongs_to_the_job() {
    let folder = tempfile::tempdir().unwrap();
    let ready = folder.path().join("ready");
    let job = ProcessJob::new().unwrap();
    let child = job.spawn(program(&folder, "parent", &ready)).unwrap();
    written(&ready).await;

    assert_eq!(job.active().unwrap(), 2);

    end(&job, child).await;
}

#[tokio::test]
async fn terminate_ends_descendants() {
    let folder = tempfile::tempdir().unwrap();
    let ready = folder.path().join("ready");
    let job = ProcessJob::new().unwrap();
    let mut child = job.spawn(program(&folder, "parent", &ready)).unwrap();
    written(&ready).await;

    job.terminate();

    assert!(job.wait_empty(EXIT_LIMIT).await);
    timeout(EXIT_LIMIT, child.wait()).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_failed_assignment_leaves_no_process() {
    let folder = tempfile::tempdir().unwrap();
    let ready = folder.path().join("ready");
    let marker = folder.path().join("ran");

    // The control: allowed to run, the program writes its marker.
    let open = ProcessJob::new().unwrap();
    let mut allowed = open.spawn(program(&folder, "mark", &marker)).unwrap();
    let status = timeout(START_LIMIT, allowed.wait()).await.unwrap().unwrap();
    assert!(status.success());
    assert!(marker.exists());
    std::fs::remove_file(&marker).unwrap();

    let full = ProcessJob::with_process_limit(1).unwrap();
    let holder = full.spawn(program(&folder, "stay", &ready)).unwrap();
    written(&ready).await;

    assert!(full.spawn(program(&folder, "mark", &marker)).is_err());

    assert_eq!(full.active().unwrap(), 1);
    end(&full, holder).await;
    // Nothing is left that could write it later.
    assert!(!marker.exists());
}
