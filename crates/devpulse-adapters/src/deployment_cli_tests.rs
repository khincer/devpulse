use std::env;

use devpulse_core::ProviderError;

use super::{classify_failure, read_bounded, resolve_tool_from};

#[test]
fn distinguishes_credentials_from_rate_limits_and_missing_resources() {
    assert!(matches!(
        classify_failure(b"gh: Bad credentials (HTTP 401)", b""),
        ProviderError::AuthRequired
    ));
    assert!(matches!(
        classify_failure(b"gh: API rate limit exceeded (HTTP 403)", b""),
        ProviderError::RequestFailed
    ));
    assert!(matches!(
        classify_failure(b"", b"Unable to locate credentials."),
        ProviderError::AuthRequired
    ));
    assert!(matches!(
        classify_failure(b"404 Not Found", b""),
        ProviderError::RequestFailed
    ));
}

#[tokio::test]
async fn oversized_provider_output_is_an_error() {
    assert!(matches!(
        read_bounded(&b"012345"[..], 5).await,
        Err(ProviderError::InvalidResponse)
    ));
    assert_eq!(read_bounded(&b"01234"[..], 5).await.unwrap(), b"01234");
}

#[test]
fn native_executable_must_come_from_an_absolute_path_entry() {
    let prefix = tempfile::tempdir().unwrap();
    let exe = prefix
        .path()
        .join(if cfg!(windows) { "gh.exe" } else { "gh" });
    std::fs::write(&exe, b"test executable").unwrap();
    let paths = env::join_paths([".".as_ref(), prefix.path()]).unwrap();
    let command = resolve_tool_from("gh", &paths).unwrap();
    assert_eq!(command.as_std().get_program(), exe.as_os_str());
}

#[cfg(windows)]
#[test]
fn railway_uses_the_installed_binary_instead_of_running_the_shim() {
    let prefix = tempfile::tempdir().unwrap();
    let exe = prefix
        .path()
        .join("node_modules/@railway/cli/bin/railway.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"test executable").unwrap();
    std::fs::write(prefix.path().join("railway.cmd"), b"do not execute").unwrap();
    let paths = env::join_paths([prefix.path()]).unwrap();
    let command = resolve_tool_from("railway", &paths).unwrap();
    assert_eq!(command.as_std().get_program(), exe.as_os_str());
}

#[cfg(windows)]
#[test]
fn vercel_runs_the_known_npm_entry_point_with_an_absolute_node() {
    let prefix = tempfile::tempdir().unwrap();
    let node = prefix.path().join("node.exe");
    let entry = prefix.path().join("node_modules/vercel/dist/vc.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&node, b"test executable").unwrap();
    std::fs::write(&entry, b"test entry point").unwrap();
    std::fs::write(prefix.path().join("vercel.cmd"), b"do not execute").unwrap();

    let paths = env::join_paths([prefix.path()]).unwrap();
    let command = resolve_tool_from("vercel", &paths).unwrap();
    assert_eq!(command.as_std().get_program(), node.as_os_str());
    assert_eq!(command.as_std().get_args().next(), Some(entry.as_os_str()));
}
