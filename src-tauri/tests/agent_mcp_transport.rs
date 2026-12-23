#![cfg(windows)]

use std::{
    fs::OpenOptions,
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, IntoRawHandle},
    },
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use devpulse_desktop::agent_ipc::{
    AgentEndpoint, AgentPipeServer, AgentProject, AgentProjectPage, AgentReply, AgentRequest,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeClient, ServerOptions},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, ERROR_SUCCESS, LocalFree,
    },
    Security::{
        ACCESS_ALLOWED_ACE,
        Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, ImpersonateAnonymousToken,
        OWNER_SECURITY_INFORMATION, RevertToSelf,
    },
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, READ_CONTROL,
        SYNCHRONIZE,
    },
    System::Threading::GetCurrentThread,
};

const LIST: AgentRequest = AgentRequest::ListProjects {
    limit: None,
    cursor: None,
};

fn endpoint() -> AgentEndpoint {
    AgentEndpoint::for_instance(Uuid::new_v4()).unwrap()
}

#[tokio::test]
async fn console_stdout_has_only_mcp_messages_and_both_tools_report_unavailable() {
    let mut child = helper(Uuid::new_v4());
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    initialize(&mut input, &mut output).await;
    let result = rpc(&mut input, &mut output, 2, "tools/list", json!({})).await;
    let mut tools: Vec<_> = result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    tools.sort_unstable();
    assert_eq!(tools, ["get_project_status", "list_projects"]);

    for (id, (name, arguments)) in [
        ("list_projects", json!({})),
        ("get_project_status", json!({"project_id":"fixture"})),
    ]
    .into_iter()
    .enumerate()
    {
        let result = rpc(
            &mut input,
            &mut output,
            id + 3,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
        .await;
        assert_unavailable(&result);
    }

    drop(input);
    let trailing = timeout(Duration::from_secs(5), output.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(trailing, 0);
    assert!(child.wait().await.unwrap().success());
}

async fn initialize(input: &mut ChildStdin, output: &mut BufReader<ChildStdout>) {
    let result = rpc(
        input,
        output,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name":"test", "version":"1"}
        }),
    )
    .await;
    assert!(result["capabilities"]["tools"].is_object());
    input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .await
        .unwrap();
}

async fn rpc(
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    id: usize,
    method: &str,
    params: Value,
) -> Value {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    input
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    timeout(Duration::from_secs(5), output.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let message: Value = serde_json::from_str(&line).expect("stdout must be MCP JSON only");
    assert_eq!(message["jsonrpc"], "2.0");
    assert_eq!(message["id"], id);
    assert!(message["result"].is_object(), "{message}");
    message["result"].clone()
}

fn assert_unavailable(result: &Value) {
    assert_eq!(result["isError"], true);
    assert_eq!(result["structuredContent"], json!({"code":"unavailable"}));
}

#[tokio::test]
async fn mcp_bridge_returns_only_the_synthetic_provider_data() {
    let instance = Uuid::new_v4();
    let endpoint = AgentEndpoint::for_instance(instance).unwrap();
    let _server = AgentPipeServer::start(&endpoint, |request| async move {
        assert_eq!(
            request,
            AgentRequest::ListProjects {
                limit: Some(3),
                cursor: Some("fixture-cursor".into())
            },
        );
        AgentReply::ListProjects(AgentProjectPage {
            projects: vec![AgentProject {
                project_id: "fixture-id".into(),
                display_name: "Fixture".into(),
            }],
            next_cursor: None,
        })
    })
    .unwrap();

    let mut child = helper(instance);
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    initialize(&mut input, &mut output).await;
    let result = rpc(
        &mut input,
        &mut output,
        2,
        "tools/call",
        json!({"name":"list_projects","arguments":{"limit":3,"cursor":"fixture-cursor"}}),
    )
    .await;
    assert_ne!(result["isError"], true);
    assert_eq!(
        result["structuredContent"],
        json!({"projects":[{"project_id":"fixture-id","display_name":"Fixture"}]})
    );
}

fn helper(instance: Uuid) -> Child {
    Command::new(env!("CARGO_BIN_EXE_devpulse-mcp"))
        .env("DEVPULSE_AGENT_INSTANCE", instance.to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[tokio::test]
async fn pipe_endpoint_cannot_be_replaced_by_another_instance() {
    let endpoint = endpoint();
    let server = AgentPipeServer::start(&endpoint, |_| async { fixture_reply() }).unwrap();
    assert!(AgentPipeServer::start(&endpoint, |_| async { AgentReply::Unavailable }).is_err());
    assert!(
        ServerOptions::new()
            .max_instances(1)
            .create(endpoint.pipe_name())
            .is_err()
    );
    assert_eq!(endpoint.request(LIST).await, fixture_reply());
    server.shutdown().await;
    assert_eq!(endpoint.request(LIST).await, AgentReply::Unavailable);
}

#[tokio::test]
async fn kernel_pipe_acl_grants_access_only_to_the_owner_sid() {
    let endpoint = endpoint();
    let _server = AgentPipeServer::start(&endpoint, |_| async { fixture_reply() }).unwrap();
    let pipe = raw_open(endpoint.pipe_name()).unwrap();
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: This is a live READ_CONTROL handle, and all out-pointers are valid.
    let status = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    assert_eq!(status, ERROR_SUCCESS);
    struct Descriptor(windows_sys::Win32::Foundation::HLOCAL);
    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: GetSecurityInfo allocated this descriptor with LocalAlloc.
            unsafe { LocalFree(self.0) };
        }
    }
    let _descriptor = Descriptor(descriptor);
    assert!(!dacl.is_null());
    // SAFETY: All these pointers reference the live descriptor returned by Win32.
    unsafe {
        assert_eq!((*dacl).AceCount, 1);
        let mut ace = null_mut();
        assert_ne!(GetAce(dacl, 0, &mut ace), 0);
        let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
        assert_eq!(ace.Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
        assert_ne!(
            EqualSid(owner, (&raw const ace.SidStart).cast_mut().cast()),
            0
        );
        assert_eq!(
            ace.Mask,
            FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE
        );
    }
}

#[tokio::test]
async fn a_client_without_the_current_user_sid_cannot_open_the_pipe() {
    let endpoint = endpoint();
    let _server = AgentPipeServer::start(&endpoint, |_| async { fixture_reply() }).unwrap();
    // SAFETY: This test impersonates only its current OS thread and restores it
    // before returning. There is no await while impersonation is active.
    let denied = unsafe {
        assert_ne!(ImpersonateAnonymousToken(GetCurrentThread()), 0);
        let result = raw_open(endpoint.pipe_name());
        assert_ne!(RevertToSelf(), 0);
        result
    };
    assert_eq!(
        denied.unwrap_err().raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    assert_eq!(endpoint.request(LIST).await, fixture_reply());
}

#[tokio::test]
async fn pipe_rejects_a_client_using_the_smb_namespace() {
    let endpoint = endpoint();
    let _server = AgentPipeServer::start(&endpoint, |_| async { fixture_reply() }).unwrap();
    let remote = endpoint
        .pipe_name()
        .replacen(r"\\.\pipe\", r"\\localhost\pipe\", 1);
    let attempt = tokio::task::spawn_blocking(move || raw_open(&remote))
        .await
        .unwrap();
    assert_eq!(
        attempt.unwrap_err().raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    assert_eq!(endpoint.request(LIST).await, fixture_reply());
}

#[tokio::test]
async fn malformed_oversized_and_wrong_version_requests_do_not_reach_provider() {
    let endpoint = endpoint();
    let calls = Arc::new(AtomicUsize::new(0));
    let _server = AgentPipeServer::start(&endpoint, {
        let calls = calls.clone();
        move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            async { fixture_reply() }
        }
    })
    .unwrap();

    let invalid = [
        b"{\"version\":2,\"request\":{\"operation\":\"list_projects\"}}".as_slice(),
        b"{\"version\":1,\"request\":{\"operation\":\"refresh\"}}",
        b"{\"version\":1,\"request\":{\"operation\":\"list_projects\",\"path\":\"private\"}}",
        b"{\"version\":1,\"request\":{\"operation\":\"get_project_status\"}}",
        b"{\"version\":1,\"request\":{\"operation\":\"list_projects\"},\"secret\":true}",
        b"\xff",
        b"",
    ];
    for bytes in invalid {
        let mut pipe = raw_client(&endpoint).await;
        let mut frame = (bytes.len() as u32).to_be_bytes().to_vec();
        frame.extend(bytes);
        pipe.write_all(&frame).await.unwrap();
        assert_no_response(&mut pipe).await;
    }
    let mut pipe = raw_client(&endpoint).await;
    pipe.write_all(&16_385_u32.to_be_bytes()).await.unwrap();
    assert_no_response(&mut pipe).await;
    drop(pipe);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(endpoint.request(LIST).await, fixture_reply());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn partial_frame_times_out_without_dispatch_and_releases_pipe() {
    let endpoint = endpoint();
    let calls = Arc::new(AtomicUsize::new(0));
    let _server = AgentPipeServer::start(&endpoint, {
        let calls = calls.clone();
        move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            async { fixture_reply() }
        }
    })
    .unwrap();
    let mut pipe = raw_client(&endpoint).await;
    pipe.write_all(&12_u32.to_be_bytes()).await.unwrap();
    let start = Instant::now();
    assert_no_response(&mut pipe).await;
    assert!(start.elapsed() >= Duration::from_millis(2500));
    drop(pipe);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(endpoint.request(LIST).await, fixture_reply());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn slow_and_oversized_replies_are_unavailable() {
    let slow = endpoint();
    let _slow_server = AgentPipeServer::start(&slow, |_| async {
        sleep(Duration::from_secs(10)).await;
        fixture_reply()
    })
    .unwrap();
    let start = Instant::now();
    assert_eq!(slow.request(LIST).await, AgentReply::Unavailable);
    assert!(start.elapsed() < Duration::from_secs(5));

    let oversized = endpoint();
    let _oversized_server = AgentPipeServer::start(&oversized, |_| async {
        AgentReply::ListProjects(AgentProjectPage {
            projects: vec![AgentProject {
                project_id: "id".into(),
                display_name: "x".repeat(65_536),
            }],
            next_cursor: None,
        })
    })
    .unwrap();
    assert_eq!(oversized.request(LIST).await, AgentReply::Unavailable);
}

fn fixture_reply() -> AgentReply {
    AgentReply::ListProjects(AgentProjectPage {
        projects: vec![AgentProject {
            project_id: "id".into(),
            display_name: "Fixture".into(),
        }],
        next_cursor: None,
    })
}

async fn raw_client(endpoint: &AgentEndpoint) -> NamedPipeClient {
    timeout(Duration::from_secs(5), async {
        loop {
            match raw_open(endpoint.pipe_name()) {
                // SAFETY: This test opened an overlapped named pipe. Transfer handle ownership.
                Ok(pipe) => {
                    return unsafe { NamedPipeClient::from_raw_handle(pipe.into_raw_handle()) }
                        .unwrap();
                }
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("failed to open fixture pipe: {error}"),
            }
        }
    })
    .await
    .unwrap()
}

fn raw_open(name: &str) -> io::Result<std::fs::File> {
    OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .share_mode(0)
        .open(name)
}

async fn assert_no_response(pipe: &mut NamedPipeClient) {
    match timeout(Duration::from_secs(5), pipe.read_u8())
        .await
        .unwrap()
    {
        Err(error) => assert!(
            // An explicit server-side disconnect can surface as the Win32 error directly.
            error.raw_os_error() == Some(ERROR_PIPE_NOT_CONNECTED as i32)
                || matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::NotConnected
                ),
            "{error}"
        ),
        Ok(_) => panic!("invalid input received a response"),
    }
}
