//! What the approval helper and its private pipe accept, without a provider.
#![cfg(windows)]
use devpulse_core::{RunOutcome, SessionState};
use devpulse_desktop::{
    approval_ipc::{Answer, ApprovalEndpoint, ApprovalRequest, answer, receive},
    approval_request::present,
    simulated_provider::ended_as,
};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    time::timeout,
};
use uuid::Uuid;

fn request(tool: &str, input: Value) -> ApprovalRequest {
    ApprovalRequest {
        tool_name: tool.into(),
        input,
        tool_use_id: "call-1".into(),
    }
}

fn edit(path: &str, new: &str) -> ApprovalRequest {
    request(
        "Edit",
        json!({"file_path": path, "old_string": "a", "new_string": new}),
    )
}

#[test]
fn a_request_is_shown_in_full_or_not_at_all() {
    let shown = present(&request(
        "Edit",
        json!({"file_path": "docs/a.txt", "old_string": "a", "new_string": "b\n\"c\"", "replace_all": true}),
    ))
    .unwrap();
    assert_eq!(
        shown.resources,
        [
            r#"file_path: "docs/a.txt""#,
            r#"old_string: "a""#,
            r#"new_string: "b\n\"c\"""#,
            "replace_all: true",
        ]
    );
    let write = request("Write", json!({"file_path": "a.txt", "content": "x"}));
    assert_eq!(present(&write).unwrap().resources.len(), 2);

    let limit = 1024 - r#"new_string: """#.len();
    assert!(present(&edit("a.txt", &"x".repeat(limit))).is_ok());
    assert!(present(&edit("a.txt", &"x".repeat(limit + 1))).is_err());
}

#[test]
fn only_known_edits_can_be_shown() {
    for refused in [
        request("Bash", json!({"command": "dir"})),
        request(
            "edit",
            json!({"file_path": "a", "old_string": "a", "new_string": "b"}),
        ),
        request("Edit", json!({"file_path": "a", "old_string": "a"})),
        request(
            "Edit",
            json!({"file_path": "a", "old_string": "a", "new_string": 1}),
        ),
        request(
            "Edit",
            json!({"file_path": "a", "old_string": "a", "new_string": "b", "replace_all": "yes"}),
        ),
        request(
            "Write",
            json!({"file_path": "a", "content": "b", "mode": "x"}),
        ),
        request("Write", json!("text")),
        request("Write", Value::Null),
    ] {
        assert!(present(&refused).is_err(), "{refused:?}");
    }
}

#[test]
fn paths_outside_the_run_folder_and_hidden_text_are_refused() {
    for path in [
        "",
        ".",
        "..",
        "../a",
        "a/../b",
        "/a",
        "\\a",
        "C:\\a",
        "C:a",
        "\\\\server\\a",
        "a//b",
        "a.txt:stream",
        "a.",
        "a ",
        "NUL",
        "con.txt",
        "com1.txt",
        "a/LPT0",
        "COM\u{b2}",
        "a?",
        "a\nb",
    ] {
        assert!(present(&edit(path, "b")).is_err(), "{path:?}");
    }
    for text in [
        "\u{202e}b",
        "a\u{200b}b",
        "\u{feff}",
        "\u{1b}[0m",
        "\u{2066}",
        "\0",
        "\u{e0041}",
        "a\u{a0}b",
        "a\u{1680}b",
        "a\u{2000}b",
        "a\u{200a}b",
        "a\u{202f}b",
        "a\u{205f}b",
        "a\u{3000}b",
        "a\u{2800}b",
        "\u{1bca0}",
        "\u{1bca3}",
        "\u{1d173}",
        "\u{1d17a}",
    ] {
        assert!(present(&edit("a.txt", text)).is_err(), "{text:?}");
    }
    assert!(present(&edit("a.txt", "é  日本\t\r\n")).is_ok());
    for path in ["comm.rs", "src/comp.ts", "comb.py", "lpts", "com10"] {
        assert!(present(&edit(path, "b")).is_ok(), "{path:?}");
    }
}

#[test]
fn only_a_complete_successful_result_counts_as_success() {
    use {RunOutcome as O, SessionState as S};
    let result = |subtype: &str, error: bool, reason: &str| {
        json!({"type":"result","subtype":subtype,"is_error":error,"terminal_reason":reason})
            .to_string()
    };
    let ok = result("success", false, "completed");
    let unknown = (S::Interrupted, O::Unknown);
    for (code, output, denied, expected) in [
        (Some(0), ok.clone(), false, (S::Idle, O::Succeeded)),
        (Some(0), ok.clone(), true, (S::Idle, O::Denied)),
        (
            Some(0),
            format!("{{\"type\":\"new\"}}\n{ok}\n"),
            false,
            (S::Idle, O::Succeeded),
        ),
        (Some(1), ok.clone(), false, unknown.clone()),
        (None, ok.clone(), false, unknown.clone()),
        (Some(0), String::new(), false, unknown.clone()),
        (Some(0), format!("not json\n{ok}"), false, unknown.clone()),
        (Some(0), result("success", false, "other"), false, unknown),
        (
            Some(0),
            result("success", true, "completed"),
            false,
            (S::Failed, O::Failed),
        ),
        (
            Some(1),
            result("error_max_turns", false, "x"),
            true,
            (S::Failed, O::Failed),
        ),
    ] {
        assert_eq!(
            ended_as(code, Some(output.as_bytes()), denied),
            expected,
            "{code:?} {output}"
        );
    }
    assert_eq!(ended_as(Some(0), None, false), (S::Interrupted, O::Unknown));
}

struct Helper {
    child: Child,
    output: BufReader<tokio::process::ChildStdout>,
}

impl Helper {
    async fn start(pipe: &str, run: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devpulse-approvals"))
            .env("DEVPULSE_APPROVAL_PIPE", pipe)
            .env("DEVPULSE_APPROVAL_RUN", run)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut helper = Self { child, output };
        let info = helper
            .rpc(
                "initialize",
                json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
            )
            .await;
        assert_eq!(info["serverInfo"]["name"], "devpulse_approvals");
        helper
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        helper
    }

    async fn send(&mut self, message: Value) {
        let input = self.child.stdin.as_mut().unwrap();
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .await;
        let mut line = String::new();
        timeout(Duration::from_secs(10), self.output.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }

    /// Exactly one text block, holding nothing but the documented reply.
    async fn decide(&mut self, arguments: Value) -> Value {
        let result = self
            .rpc("tools/call", json!({"name":"decide","arguments":arguments}))
            .await;
        let content = result["content"].as_array().expect("a tool result");
        assert_eq!(content.len(), 1);
        assert!(result.get("structuredContent").is_none());
        serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
    }
}

fn arguments() -> Value {
    json!({"tool_name":"Write","input":{"file_path":"a.txt","content":"x"},"tool_use_id":"call-1"})
}

fn assert_denied(reply: &Value) {
    assert_eq!(reply["behavior"], "deny", "{reply}");
    assert!(reply["message"].as_str().is_some_and(|m| !m.is_empty()));
    assert_eq!(reply.as_object().unwrap().len(), 2, "{reply}");
}

#[tokio::test]
async fn the_helper_offers_one_tool_and_relays_one_answer() {
    let run = Uuid::new_v4();
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut pipe = endpoint.listen().unwrap();
    let mut helper = Helper::start(endpoint.pipe_name(), &run.to_string()).await;
    let tools = helper.rpc("tools/list", json!({})).await;
    assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
    assert_eq!(tools["tools"][0]["name"], "decide");

    for (reply, expected) in [
        (Answer::Allow, json!({"behavior":"allow"})),
        (
            Answer::Deny("No.".into()),
            json!({"behavior":"deny","message":"No."}),
        ),
    ] {
        let serve = async {
            pipe.connect().await.unwrap();
            let request = receive(&mut pipe, run).await.unwrap();
            assert_eq!(request.tool_name, "Write");
            assert!(answer(&mut pipe, run, reply).await, "not confirmed as read");
            pipe.disconnect().unwrap();
        };
        let ((), relayed) = tokio::join!(serve, helper.decide(arguments()));
        assert_eq!(relayed, expected);
    }
}

/// Devpulse then denies it with a reason that Claude can act on.
#[tokio::test]
async fn a_request_too_large_to_show_still_arrives() {
    let run = Uuid::new_v4();
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut pipe = endpoint.listen().unwrap();
    let mut helper = Helper::start(endpoint.pipe_name(), &run.to_string()).await;
    let content = "x".repeat(900_000);
    let large = json!({"tool_name":"Write","input":{"content":content},"tool_use_id":"a"});
    let serve = async {
        pipe.connect().await.unwrap();
        let request = receive(&mut pipe, run).await.unwrap();
        assert_eq!(request.input["content"], content);
        assert!(answer(&mut pipe, run, Answer::Deny("Too large.".into())).await);
    };
    let ((), relayed) = tokio::join!(serve, helper.decide(large));
    assert_eq!(relayed, json!({"behavior":"deny","message":"Too large."}));
}

#[tokio::test]
async fn the_helper_denies_when_it_cannot_ask() {
    let run = Uuid::new_v4().to_string();
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut alone = Helper::start(endpoint.pipe_name(), &run).await;
    assert_denied(&alone.decide(arguments()).await);

    let mut helper = Helper::start(endpoint.pipe_name(), &run).await;
    let _pipe = endpoint.listen().unwrap();
    let huge =
        json!({"tool_name":"Write","input":{"content":"x".repeat(1_100_000)},"tool_use_id":"a"});
    assert_denied(&helper.decide(huge).await);
    for (pipe, run) in [
        (r"\\.\pipe\somebody-else", run.as_str()),
        (endpoint.pipe_name(), "not-a-run"),
    ] {
        assert_denied(&Helper::start(pipe, run).await.decide(arguments()).await);
    }
}

#[tokio::test]
async fn an_unreadable_request_is_reported_but_denied_whatever_the_answer() {
    let run = Uuid::new_v4();
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut pipe = endpoint.listen().unwrap();
    let mut helper = Helper::start(endpoint.pipe_name(), &run.to_string()).await;
    for malformed in [
        json!({}),
        json!({"tool_name":"Write","input":{}}),
        json!({"tool_name":1,"input":{},"tool_use_id":"a"}),
        json!({"tool_name":"Write","input":{},"tool_use_id":"a","approved":true}),
    ] {
        let serve = async {
            pipe.connect().await.unwrap();
            let request = receive(&mut pipe, run).await.unwrap();
            assert_eq!(request, ApprovalRequest::unreadable());
            assert!(present(&request).is_err());
            answer(&mut pipe, run, Answer::Allow).await;
            pipe.disconnect().unwrap();
        };
        let ((), relayed) = tokio::join!(serve, helper.decide(malformed));
        assert_denied(&relayed);
    }
}

#[tokio::test]
async fn the_helper_denies_a_lost_or_unreadable_answer() {
    let run = Uuid::new_v4();
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut pipe = endpoint.listen().unwrap();
    let mut helper = Helper::start(endpoint.pipe_name(), &run.to_string()).await;
    let wrong_run = json!({"version":1,"run_id":Uuid::new_v4(),"answer":"allow"}).to_string();
    let extra = json!({"version":1,"run_id":run,"answer":"allow","updatedInput":{}}).to_string();
    let version = json!({"version":2,"run_id":run,"answer":"allow"}).to_string();
    for reply in [
        None,
        Some("allow".into()),
        Some(wrong_run),
        Some(extra),
        Some(version),
    ] {
        let serve = async {
            pipe.connect().await.unwrap();
            receive(&mut pipe, run).await.unwrap();
            if let Some(reply) = &reply {
                pipe.write_u32(reply.len() as u32).await.unwrap();
                pipe.write_all(reply.as_bytes()).await.unwrap();
                let _ = pipe.read_u8().await;
            }
            pipe.disconnect().unwrap();
        };
        let ((), relayed) = tokio::join!(serve, helper.decide(arguments()));
        assert_denied(&relayed);
    }
}

#[tokio::test]
async fn a_request_for_another_run_is_refused() {
    let endpoint = ApprovalEndpoint::random().unwrap();
    let mut pipe = endpoint.listen().unwrap();
    let mut helper = Helper::start(endpoint.pipe_name(), &Uuid::new_v4().to_string()).await;
    let serve = async {
        pipe.connect().await.unwrap();
        assert!(receive(&mut pipe, Uuid::new_v4()).await.is_err());
        pipe.disconnect().unwrap();
    };
    let ((), relayed) = tokio::join!(serve, helper.decide(arguments()));
    assert_denied(&relayed);
}

#[tokio::test]
async fn each_pipe_is_private_and_has_one_listener() {
    let endpoint = ApprovalEndpoint::random().unwrap();
    assert_ne!(
        endpoint.pipe_name(),
        ApprovalEndpoint::random().unwrap().pipe_name()
    );
    let _pipe = endpoint.listen().unwrap();
    assert!(endpoint.listen().is_err());
}

#[test]
fn the_public_agent_tools_do_not_include_approvals() {
    let public = include_str!("../src/agent_mcp.rs");
    assert!(!public.contains("approval") && !public.contains("decide"));
}
