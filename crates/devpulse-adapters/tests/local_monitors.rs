use std::{fs, path::Path, time::Duration};

use devpulse_adapters::LocalMonitorProbe;
use devpulse_core::{CoreError, MonitorKind, MonitorProbe, MonitorStatus, Project};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};
use uuid::Uuid;

#[cfg(windows)]
#[test]
fn declares_and_updates_local_health_preserving_other_checks() {
    let root = tempfile::tempdir().unwrap();
    let folder = project(root.path()).root_path;
    let first = "http://127.0.0.1:3000/ready";
    let second = "http://[::1]:4000/health";
    assert_eq!(LocalMonitorProbe::local_health_url(&folder).unwrap(), None);
    LocalMonitorProbe::save_local_health_url(&folder, first, None).unwrap();
    assert_eq!(
        LocalMonitorProbe::local_health_url(&folder)
            .unwrap()
            .as_deref(),
        Some(first)
    );
    write_manifest(
        &folder,
        format!(
            r#"{{"checks":[{{"name":"Local app health","kind":"http","url":"{first}"}},{{"name":"Worker","kind":"process","executable":"worker.exe"}}]}}"#
        ),
    );
    assert_eq!(
        LocalMonitorProbe::save_local_health_url(&folder, second, None),
        Err(CoreError::InvalidMonitorConfig)
    );
    LocalMonitorProbe::save_local_health_url(&folder, second, Some(first)).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join(".devpulse/monitors.json")).unwrap()).unwrap();
    assert_eq!(saved["checks"][0]["url"], second);
    assert_eq!(saved["checks"][1]["executable"], "worker.exe");
}

#[cfg(windows)]
#[test]
fn does_not_replace_unsafe_or_invalid_health_configuration() {
    let root = tempfile::tempdir().unwrap();
    let folder = project(root.path()).root_path;
    let valid = "http://127.0.0.1:3000/health";
    assert_eq!(
        LocalMonitorProbe::save_local_health_url(&folder, "http://example.com/health", None),
        Err(CoreError::InvalidMonitorConfig)
    );
    assert!(!folder.join(".devpulse").exists());
    write_manifest(&folder, "not json");
    assert_eq!(
        LocalMonitorProbe::save_local_health_url(&folder, valid, None),
        Err(CoreError::InvalidMonitorConfig)
    );
    assert_eq!(
        fs::read_to_string(folder.join(".devpulse/monitors.json")).unwrap(),
        "not json"
    );
    write_manifest(
        &folder,
        r#"{"checks":[{"name":"Local app health","kind":"process","executable":"worker.exe"}]}"#,
    );
    assert_eq!(
        LocalMonitorProbe::save_local_health_url(&folder, valid, None),
        Err(CoreError::InvalidMonitorConfig)
    );
}

fn project(path: &Path) -> Project {
    Project {
        id: Uuid::new_v4(),
        name: "Fixture".to_owned(),
        root_path: path.canonicalize().unwrap(),
        trusted: true,
    }
}

fn write_manifest(root: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(root.join(".devpulse")).unwrap();
    fs::write(root.join(".devpulse/monitors.json"), content).unwrap();
}

#[cfg(windows)]
#[test]
fn does_not_write_a_monitor_manifest_through_a_junction() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let folder = project(root.path()).root_path;
    let junction = root.path().join(".devpulse");
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "New-Item -ErrorAction Stop -ItemType Junction -Path $env:MONITOR_FIXTURE_LINK -Target $env:MONITOR_FIXTURE_TARGET | Out-Null"])
        .env("MONITOR_FIXTURE_LINK", &junction)
        .env("MONITOR_FIXTURE_TARGET", outside.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        LocalMonitorProbe::save_local_health_url(&folder, "http://127.0.0.1:3000/health", None),
        Err(CoreError::InvalidMonitorConfig),
    );
    assert!(!outside.path().join("monitors.json").exists());
}

#[tokio::test]
async fn missing_manifest_means_no_checks() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        LocalMonitorProbe
            .check(&project(root.path()))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rejects_invalid_config_before_opening_any_connection() {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = listener.local_addr().unwrap();
    write_manifest(
        root.path(),
        format!(
            r#"{{"checks":[{{"name":"Fixture","kind":"http","url":"http://{target}/health"}},{{"name":"Fixture","kind":"process","executable":"worker.exe"}}]}}"#
        ),
    );
    assert_eq!(
        LocalMonitorProbe
            .check(&project(root.path()))
            .await
            .unwrap_err(),
        CoreError::InvalidMonitorConfig
    );
    assert!(
        timeout(Duration::from_millis(80), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn accepts_only_literal_loopback_http_without_query_credentials_or_fragment() {
    let root = tempfile::tempdir().unwrap();
    for url in [
        "https://127.0.0.1:3000/",
        "http://localhost:3000/",
        "http://127.1:3000/",
        "http://%31%32%37.0.0.1/",
        "http://192.0.2.1:3000/",
        "http://[::ffff:192.0.2.1]:3000/",
        "http://127.0.0.1/?secret=example",
        "http://127.0.0.1/#fragment",
        "http://user@127.0.0.1/",
        "http://@127.0.0.1/",
    ] {
        write_manifest(
            root.path(),
            format!(r#"{{"checks":[{{"name":"Fixture","kind":"http","url":"{url}"}}]}}"#),
        );
        assert_eq!(
            LocalMonitorProbe
                .check(&project(root.path()))
                .await
                .unwrap_err(),
            CoreError::InvalidMonitorConfig,
            "{url}"
        );
    }
}

#[tokio::test]
async fn rejects_unbounded_and_unknown_manifest_data() {
    let root = tempfile::tempdir().unwrap();
    for invalid in [
        r#"{"checks":[],"extra":true}"#.to_owned(),
        r#"{"checks":[{"name":"Worker","kind":"process","executable":"worker.exe","args":["run"]}]}"#.to_owned(),
        r#"{"checks":[{"name":"Worker","kind":"process","executable":"C:\\scripts\\worker.exe"}]}"#.to_owned(),
        serde_json::json!({"checks": (0..9).map(|n| serde_json::json!({"name": n.to_string(), "kind": "process", "executable": "worker.exe"})).collect::<Vec<_>>()}).to_string(),
        format!(r#"{{"checks":[]}}{}"#, " ".repeat(32_768)),
    ] {
        write_manifest(root.path(), invalid);
        assert_eq!(LocalMonitorProbe.check(&project(root.path())).await.unwrap_err(), CoreError::InvalidMonitorConfig);
    }
}

#[cfg(any(windows, unix))]
#[tokio::test]
async fn rejects_a_manifest_hard_linked_from_outside_the_root() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_manifest = outside.path().join("monitors.json");
    fs::write(&outside_manifest, r#"{"checks":[]}"#).unwrap();
    fs::create_dir(root.path().join(".devpulse")).unwrap();
    fs::hard_link(
        &outside_manifest,
        root.path().join(".devpulse/monitors.json"),
    )
    .unwrap();
    assert_eq!(
        LocalMonitorProbe
            .check(&project(root.path()))
            .await
            .unwrap_err(),
        CoreError::InvalidMonitorConfig
    );
}

#[tokio::test]
async fn captures_status_and_latency_without_waiting_for_body() {
    let root = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    write_manifest(
        root.path(),
        format!(
            r#"{{"checks":[{{"name":"Fixture","kind":"http","url":"http://{}/health"}}]}}"#,
            server.local_addr().unwrap()
        ),
    );
    let response = tokio::spawn(async move {
        let (mut socket, _) = server.accept().await.unwrap();
        assert_health_request(&mut socket).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\n")
            .await
            .unwrap();
        sleep(Duration::from_secs(5)).await;
    });
    let records = timeout(
        Duration::from_secs(1),
        LocalMonitorProbe.check(&project(root.path())),
    )
    .await
    .unwrap()
    .unwrap();
    response.abort();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.name, "Fixture");
    assert_eq!(record.kind, MonitorKind::Http);
    assert_eq!(record.status, MonitorStatus::Healthy);
    assert_eq!(record.http_status, Some(200));
    assert!(record.latency_ms.is_some());
}

#[tokio::test]
async fn supports_literal_ipv6_loopback_when_available() {
    let Ok(server) = TcpListener::bind("[::1]:0").await else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    write_manifest(
        root.path(),
        format!(
            r#"{{"checks":[{{"name":"Fixture","kind":"http","url":"http://{}/health"}}]}}"#,
            server.local_addr().unwrap()
        ),
    );
    let response = tokio::spawn(async move {
        let (mut socket, _) = server.accept().await.unwrap();
        assert_health_request(&mut socket).await;
        socket
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    });
    let records = LocalMonitorProbe
        .check(&project(root.path()))
        .await
        .unwrap();
    assert_eq!(records[0].status, MonitorStatus::Healthy);
    assert_eq!(records[0].http_status, Some(204));
    response.await.unwrap();
}

#[tokio::test]
async fn never_follows_redirects() {
    let root = tempfile::tempdir().unwrap();
    let redirector = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let location = destination.local_addr().unwrap();
    write_manifest(
        root.path(),
        format!(
            r#"{{"checks":[{{"name":"Fixture","kind":"http","url":"http://{}/health"}}]}}"#,
            redirector.local_addr().unwrap()
        ),
    );
    let response = tokio::spawn(async move {
        let (mut socket, _) = redirector.accept().await.unwrap();
        assert_health_request(&mut socket).await;
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{location}/health\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
    });
    let records = LocalMonitorProbe
        .check(&project(root.path()))
        .await
        .unwrap();
    response.await.unwrap();
    assert_eq!(records[0].status, MonitorStatus::Unhealthy);
    assert_eq!(records[0].http_status, Some(302));
    assert!(
        timeout(Duration::from_millis(80), destination.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn slow_http_checks_are_bounded_and_do_not_run_serially() {
    let root = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = server.local_addr().unwrap();
    write_manifest(
        root.path(),
        format!(
            r#"{{"checks":[{{"name":"First","kind":"http","url":"http://{target}/health"}},{{"name":"Second","kind":"http","url":"http://{target}/health"}}]}}"#
        ),
    );
    let response = tokio::spawn(async move {
        let (first, _) = server.accept().await.unwrap();
        let (second, _) = server.accept().await.unwrap();
        sleep(Duration::from_secs(5)).await;
        drop((first, second));
    });
    let records = timeout(
        Duration::from_secs(3),
        LocalMonitorProbe.check(&project(root.path())),
    )
    .await
    .unwrap()
    .unwrap();
    response.abort();
    assert_eq!(records.len(), 2);
    for record in records {
        assert_eq!(record.status, MonitorStatus::Unavailable);
        assert_eq!(record.http_status, None);
    }
}

#[cfg(windows)]
#[tokio::test]
async fn process_checks_match_exact_executable_name_case_insensitively() {
    let root = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let executable = executable.file_name().unwrap().to_str().unwrap();
    write_manifest(
        root.path(),
        serde_json::json!({"checks":[
            {"name":"Current", "kind":"process", "executable":executable.to_ascii_uppercase()},
            {"name":"Partial", "kind":"process", "executable":"local_monitors.exe"},
        ]})
        .to_string(),
    );
    let records = LocalMonitorProbe
        .check(&project(root.path()))
        .await
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].kind, MonitorKind::Process);
    assert_eq!(records[0].status, MonitorStatus::Healthy);
    assert_eq!(records[0].http_status, None);
    assert_eq!(records[0].latency_ms, None);
    assert_eq!(records[1].status, MonitorStatus::Unhealthy);
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_manifest_reached_through_a_symlink() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_manifest(outside.path(), r#"{"checks":[]}"#);
    std::os::unix::fs::symlink(
        outside.path().join(".devpulse"),
        root.path().join(".devpulse"),
    )
    .unwrap();
    assert_eq!(
        LocalMonitorProbe
            .check(&project(root.path()))
            .await
            .unwrap_err(),
        CoreError::InvalidMonitorConfig
    );
}

async fn assert_health_request(socket: &mut tokio::net::TcpStream) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(socket.read_u8().await.unwrap());
        assert!(request.len() < 2048);
    }
    assert!(request.starts_with(b"GET /health HTTP/1.1\r\n"));
}
