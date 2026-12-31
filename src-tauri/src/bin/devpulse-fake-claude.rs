//! Stands in for Claude Code in tests. Its prompt names a scenario. It starts the approval
//! helper from `--mcp-config` like the real program, and prints what `scripts/claude-conformance`
//! recorded from version 2.1.350, reduced to the fields that say something about a run.
use std::{
    error::Error,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
    thread::sleep,
    time::Duration,
};

use serde_json::{Value, json};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, SYNCHRONIZE,
};

const SIGNED_IN: &str = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}"#;

type Outcome<T> = Result<T, Box<dyn Error>>;

const VERSION: &str = "2.1.350";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            if let Some(delay) = beside("delay").and_then(|text| text.parse().ok()) {
                sleep(Duration::from_millis(delay));
            }
            let version = beside("version").unwrap_or(VERSION.into());
            println!("{version} (Claude Code)");
            ExitCode::SUCCESS
        }
        Some("--child") => wait_forever(),
        Some("auth") => {
            println!("{}", beside("auth").unwrap_or(SIGNED_IN.into()));
            ExitCode::SUCCESS
        }
        _ => run(&args).unwrap_or_else(|error| {
            eprintln!("the fake failed: {error}");
            ExitCode::from(99)
        }),
    }
}

/// A setting for a check, which gets no prompt: the file beside this program with its name
/// and this extension.
fn beside(extension: &str) -> Option<String> {
    fs::read_to_string(std::env::current_exe().ok()?.with_extension(extension)).ok()
}

fn run(args: &[String]) -> Outcome<ExitCode> {
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt)?;
    if beside("prompt").is_some() {
        // For a test that wants to know what this program was told.
        fs::write(std::env::current_exe()?.with_extension("prompt"), &prompt)?;
    }
    let (scenario, detail) = prompt.split_once(' ').unwrap_or((&prompt, ""));
    let (flag, conversation) = ["--session-id", "--resume"]
        .into_iter()
        .find_map(|flag| Some((flag, value(args, flag)?)))
        .ok_or("no conversation")?;
    let in_use = format!("Error: Session ID {conversation} is already in use.");
    let gone = format!("No conversation found with session ID: {conversation}");
    match (scenario, detail) {
        ("crash_early", _) => {
            eprintln!("fatal: something broke");
            return Ok(ExitCode::from(3));
        }
        ("already_in_use", "other") => {
            eprintln!("Error: Session ID 00000000-0000-4000-8000-000000000000 is already in use.");
            return Ok(ExitCode::FAILURE);
        }
        ("already_in_use", "said") => {
            eprintln!("Someone wrote: {in_use}");
            return Ok(ExitCode::FAILURE);
        }
        ("conversation_gone", "said") => {
            eprintln!("Someone wrote: {gone}");
            return Ok(ExitCode::FAILURE);
        }
        ("conversation_gone", "other") => {
            eprintln!(
                "No conversation found with session ID: 00000000-0000-4000-8000-000000000000"
            );
            return Ok(ExitCode::FAILURE);
        }
        ("conversation_gone", detail) => {
            if detail == "with_result" {
                print(
                    &json!({"type": "result", "subtype": "error_during_execution",
                    "is_error": true, "errors": [gone], "uuid": "result-1"}),
                );
            }
            eprintln!("{gone}");
            return Ok(ExitCode::FAILURE);
        }
        ("already_in_use", _) => {
            eprintln!("{in_use}");
            return Ok(ExitCode::FAILURE);
        }
        _ => {}
    }

    let config = value(args, "--mcp-config").ok_or("no MCP configuration")?;
    let mut helper = Helper::start(Path::new(config))?;
    let init = init(conversation)?;
    let mut denied = vec![];
    match scenario {
        "no_init" => wait_forever(),
        "result_without_init" => {
            say("hidden", "msg_1");
            return Ok(success(&[]));
        }
        "activity_before_init" => {
            draft("hidden");
            say("hidden", "msg_0");
        }
        "early" => {
            match detail {
                "result" => drop(success(&[])),
                "denial" => drop(success(&[json!({"tool_name": "Edit"})])),
                "failed_call" => failed_call("toolu_0", "Connection closed"),
                _ => return Err("unknown detail".into()),
            }
            print(&init);
            say("shown", "msg_1");
            // Not a repetition of the early one.
            print_success(&[], "result-2");
            return Ok(ExitCode::SUCCESS);
        }
        "asks_before_init" => denied.extend(helper.edit("toolu_1", "reviewed")?),
        "request_overtakes_init" => {
            let input = edit_input("reviewed")?;
            helper.send_decide("toolu_1", "Edit", &input)?;
            // Long enough for Devpulse to read the request first.
            sleep(Duration::from_millis(500));
            print(&init);
            use_tool("toolu_1", "Edit", &input);
            let denied = helper.decided("toolu_1", "Edit", input, apply_edit)?;
            return Ok(success(denied.as_slice()));
        }
        "asks_after_bad_init" => {
            print(&changed(init, "api_key")?);
            helper.edit("toolu_1", "reviewed")?;
            wait_forever();
        }
        "bad_init" => {
            print(&changed(init, detail)?);
            say("hidden", "msg_1");
            wait_forever();
        }
        _ => {}
    }
    print(&init);

    match scenario {
        "asks_before_init" => {}
        "hello" => say("Hello.", "msg_1"),
        "flags" => say(&format!("{flag} {conversation}"), "msg_1"),
        "repeat" => {
            say(&format!("{flag} {conversation}"), "msg_1");
            say(&prompt, "msg_2");
        }
        "private" => {
            // Repeats what must stay private everywhere it can, then ends as it was told.
            let text = private_text()?;
            print(&json!({"type": "system", "subtype": "account", "email": text, "uuid": "own-1"}));
            draft(&text);
            say(&text, "msg_1");
            tool_result("toolu_0", &text, true);
            eprintln!("{text}");
            denied.extend(helper.edit("toolu_1", &text)?);
            match detail.split(' ').next() {
                Some("crashes") => return Ok(ExitCode::from(3)),
                Some("garbles") => println!("{{not json {text}"),
                Some("fails") => {
                    print(
                        &json!({"type": "result", "subtype": "error_during_execution",
                        "is_error": true, "terminal_reason": "api_error", "errors": [text],
                        "permission_denials": [], "num_turns": 1, "uuid": "result-1"}),
                    );
                    return Ok(ExitCode::FAILURE);
                }
                _ => {}
            }
        }
        "activity_before_init" => {
            draft("shown");
            say("shown", "msg_1");
        }
        "second_init" => {
            say("before", "msg_1");
            let mut second = match detail {
                "same" => init.clone(),
                _ => changed(init.clone(), "api_key")?,
            };
            if detail != "same_id" {
                second["uuid"] = "init-2".into();
            }
            print(&second);
            say("after", "msg_2");
        }
        "replays_old_messages" => {
            say("old", "msg_1");
            say("older", "msg_2");
            print(&init);
            say("old", "msg_1");
            say("older", "msg_2");
            say("new", "msg_3");
        }
        "edit" => denied.extend(helper.edit("toolu_1", "reviewed")?),
        "two_edits" => {
            denied.extend(helper.edit("toolu_1", "reviewed")?);
            denied.extend(helper.edit("toolu_2", "published")?);
        }
        "repeated_id" => {
            denied.extend(helper.edit("toolu_1", "reviewed")?);
            denied.extend(helper.edit("toolu_1", "published")?);
        }
        "write" => denied.extend(helper.write("toolu_1", "new.txt", "new\n")?),
        "pipe_breaks" => {
            // Hangs up without asking anything.
            open_pipe(&read_server(Path::new(config))?)?;
            wait_forever();
        }
        "answer_unconfirmed" => {
            let pipe = ask_without_confirming(&read_server(Path::new(config))?)?;
            match detail {
                "fails" => print_over_budget(),
                _ => print_success(&[], "result-1"),
            }
            drop(pipe);
            wait_forever();
        }
        "helper_dies" => {
            match detail {
                "asked" | "asked_and_hangs" => {
                    let input = edit_input("reviewed")?;
                    use_tool("toolu_1", "Edit", &input);
                    helper.send_decide("toolu_1", "Edit", &input)?;
                    wait_for_go();
                    helper.process.kill()?;
                    if detail == "asked_and_hangs" {
                        wait_forever();
                    }
                    failed_call("toolu_1", "Connection closed");
                }
                "between" => {
                    helper.process.kill()?;
                    use_tool("toolu_1", "Edit", &edit_input("reviewed")?);
                    failed_call(
                        "toolu_1",
                        "MCP server \"devpulse_approvals\" is not connected",
                    );
                }
                "closed" => {
                    denied.extend(helper.edit("toolu_1", "reviewed")?);
                    helper.process.kill()?;
                    use_tool("toolu_2", "Edit", &edit_input("published")?);
                    failed_call("toolu_2", "Connection closed");
                }
                "restarted" => {
                    helper.process.kill()?;
                    helper = Helper::start(Path::new(config))?;
                    denied.extend(helper.edit("toolu_1", "reviewed")?);
                }
                _ => return Err("unknown detail".into()),
            }
            say("done", "msg_9");
        }
        "crash" => {
            eprintln!("fatal: something broke");
            return Ok(ExitCode::from(3));
        }
        "malformed" => println!("{{not json"),
        "silent" => wait_forever(),
        "child_process" => {
            // It keeps the output open and works in the project, like a real descendant.
            Command::new(std::env::current_exe()?)
                .arg("--child")
                .stdin(Stdio::null())
                .spawn()?;
            if detail == "asks" {
                denied.extend(helper.edit("toolu_1", "reviewed")?);
            } else {
                wait_for_go();
            }
        }
        "not_signed_in" => {
            let text = "Not logged in · Please run /login";
            let mut said = assistant(json!({"type": "text", "text": text}), "msg_1");
            said["error"] = "authentication_failed".into();
            said["is_api_error_message"] = true.into();
            said["api_error"] = "no_credential".into();
            print(&said);
            print(
                &json!({"type": "result", "subtype": "success", "is_error": true,
                "api_error": "no_credential", "terminal_reason": "api_error", "result": text,
                "permission_denials": [], "num_turns": 1, "uuid": "result-1"}),
            );
            return Ok(ExitCode::FAILURE);
        }
        "budget" => {
            use_tool("toolu_1", "Edit", &edit_input("reviewed")?);
            print_over_budget();
            return Ok(ExitCode::FAILURE);
        }
        "/init" => {
            let text = "/init isn't available in this environment.";
            say(text, "msg_1");
            // Without a `terminal_reason`, as recorded.
            print(
                &json!({"type": "result", "subtype": "success", "is_error": false,
                "result": text, "permission_denials": [], "num_turns": 0, "uuid": "result-1"}),
            );
            return Ok(ExitCode::SUCCESS);
        }
        _ => return Err("unknown scenario".into()),
    }
    Ok(success(&denied))
}

fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let position = args.iter().position(|arg| arg == flag)?;
    args.get(position + 1).map(String::as_str)
}

fn wait_forever() -> ! {
    loop {
        sleep(Duration::from_secs(60));
    }
}

/// Until the test creates this file in the project.
fn wait_for_go() {
    while !Path::new("go").exists() {
        sleep(Duration::from_millis(20));
    }
}

/// Flushed, because a test waits for each line.
fn print(message: &Value) {
    println!("{message}");
    let _ = std::io::stdout().flush();
}

fn init(conversation: &str) -> Outcome<Value> {
    let folder = std::env::current_dir()?;
    let folder = folder.to_str().ok_or("a folder that is not Unicode")?;
    Ok(json!({
        "type": "system",
        "subtype": "init",
        "cwd": folder,
        "session_id": conversation,
        "tools": ["Edit", "Glob", "Grep", "Read", "Write"],
        "mcp_servers": [
            {"name": "devpulse_approvals", "status": "connected", "source": "dynamic"}
        ],
        "model": "claude-opus-5-5",
        "permissionMode": "default",
        "slash_commands": [],
        "apiKeySource": "none",
        "claude_code_version": VERSION,
        "skills": [],
        "plugins": [
            {"name": "cc-plugin-privacy", "path": "builtin", "source": "cc-plugin-privacy@builtin"}
        ],
        "original_cwd": folder,
        "additional_directories": [],
        "uuid": "init-1",
    }))
}

fn changed(mut init: Value, change: &str) -> Outcome<Value> {
    let (field, value) = match change {
        "extra_tool" => (
            "tools",
            json!(["Bash", "Edit", "Glob", "Grep", "Read", "Write"]),
        ),
        "missing_tool" => ("tools", json!(["Edit", "Glob", "Grep", "Read"])),
        "no_tools" => ("tools", Value::Null),
        "extra_server" => (
            "mcp_servers",
            json!([{"name": "devpulse_approvals", "status": "connected"},
                {"name": "other", "status": "connected"}]),
        ),
        "failed_server" => (
            "mcp_servers",
            json!([{"name": "devpulse_approvals", "status": "failed"}]),
        ),
        "no_server" => ("mcp_servers", json!([])),
        "permission_mode" => ("permissionMode", "acceptEdits".into()),
        "version" => ("claude_code_version", "2.1.351".into()),
        "folder" => ("cwd", "C:\\".into()),
        "additional_folder" => ("additional_directories", json!(["C:\\"])),
        "conversation" => ("session_id", "00000000-0000-4000-8000-000000000000".into()),
        "plugin" => (
            "plugins",
            json!([{"name": "other", "path": "builtin", "source": "other@market"}]),
        ),
        "plugin_path" => (
            "plugins",
            json!([{"name": "other", "path": "C:\\other", "source": "other@builtin"}]),
        ),
        "no_plugins" => ("plugins", Value::Null),
        "api_key" => ("apiKeySource", "ANTHROPIC_API_KEY".into()),
        "account" => ("apiKeySource", private_text()?.into()),
        _ => return Err("unknown change".into()),
    };
    init[field] = value;
    Ok(init)
}

fn assistant(block: Value, id: &str) -> Value {
    json!({"type": "assistant", "message": {"id": id, "type": "message", "role": "assistant",
        "content": [block]}, "parent_tool_use_id": null, "uuid": format!("said-{id}")})
}

fn say(text: &str, id: &str) {
    print(&assistant(json!({"type": "text", "text": text}), id));
}

fn draft(text: &str) {
    for event in [
        json!({"type": "message_start", "message": {"id": "msg_1"}}),
        json!({"type": "content_block_start", "index": 0}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": text}}),
    ] {
        print(&json!({"type": "stream_event", "event": event}));
    }
}

fn success(denied: &[Value]) -> ExitCode {
    print_success(denied, "result-1");
    ExitCode::SUCCESS
}

fn print_success(denied: &[Value], id: &str) {
    print(
        &json!({"type": "result", "subtype": "success", "is_error": false,
        "terminal_reason": "completed", "result": "done", "permission_denials": denied,
        "num_turns": 1, "uuid": id}),
    );
}

fn print_over_budget() {
    print(
        &json!({"type": "result", "subtype": "error_max_budget_usd", "is_error": true,
        "terminal_reason": "budget_exhausted", "errors": ["Reached maximum budget ($5)"],
        "permission_denials": [], "num_turns": 1, "uuid": "result-1"}),
    );
}

fn edit_input(new: &str) -> Outcome<Value> {
    let file = std::env::current_dir()?.join("example.txt");
    // What an earlier edit wrote, if there was one.
    let old = match fs::read_to_string(&file)? {
        content if content.contains("reviewed") => "reviewed",
        _ => "draft",
    };
    Ok(json!({"replace_all": false, "file_path": file, "old_string": old, "new_string": new}))
}

/// What a test wants to find nowhere else.
fn private_text() -> Outcome<String> {
    Ok(fs::read_to_string("private.txt")?)
}

fn read_server(config: &Path) -> Outcome<Value> {
    let mut config: Value = serde_json::from_slice(&fs::read(config)?)?;
    Ok(config["mcpServers"]["devpulse_approvals"].take())
}

/// Whatever else is in the file by now, as recorded from the real program.
fn apply_edit(input: &Value) -> Outcome<()> {
    let text = |key: &str| input[key].as_str().ok_or("not text");
    let content = fs::read_to_string("example.txt")?;
    let edited = content.replacen(text("old_string")?, text("new_string")?, 1);
    Ok(fs::write("example.txt", edited)?)
}

/// Takes the helper's place.
fn open_pipe(server: &Value) -> Outcome<fs::File> {
    let pipe = server["env"]["DEVPULSE_APPROVAL_PIPE"].as_str();
    Ok(fs::OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .open(pipe.ok_or("no pipe")?)?)
}

/// Asks for an edit and reads the answer, but does not confirm it.
fn ask_without_confirming(server: &Value) -> Outcome<fs::File> {
    let mut pipe = open_pipe(server)?;
    let request = json!({"tool_name": "Edit", "input": edit_input("reviewed")?,
        "tool_use_id": "toolu_1"});
    let run_id = &server["env"]["DEVPULSE_APPROVAL_RUN"];
    let frame = json!({"version": 1, "run_id": run_id, "request": request}).to_string();
    pipe.write_all(&u32::try_from(frame.len())?.to_be_bytes())?;
    pipe.write_all(frame.as_bytes())?;
    let mut length = [0; 4];
    pipe.read_exact(&mut length)?;
    pipe.read_exact(&mut vec![0; u32::from_be_bytes(length) as usize])?;
    Ok(pipe)
}

fn use_tool(id: &str, tool: &str, input: &Value) {
    let block = json!({"type": "tool_use", "id": id, "name": tool, "input": input});
    print(&assistant(block, id));
}

fn tool_result(id: &str, content: &str, is_error: bool) {
    let mut block = json!({"type": "tool_result", "content": content, "tool_use_id": id});
    if is_error {
        block["is_error"] = true.into();
    }
    print(
        &json!({"type": "user", "message": {"role": "user", "content": [block]},
        "uuid": format!("result-of-{id}")}),
    );
}

/// What the program prints when it could not ask.
fn failed_call(id: &str, reason: &str) {
    let text = format!("<tool_use_error>Error calling tool (Edit): {reason}</tool_use_error>");
    tool_result(id, &text, true);
}

struct Helper {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Helper {
    fn start(config: &Path) -> Outcome<Self> {
        let server = read_server(config)?;
        let mut command = Command::new(server["command"].as_str().ok_or("no helper")?);
        for (name, value) in server["env"].as_object().ok_or("no environment")? {
            command.env(name, value.as_str().ok_or("not text")?);
        }
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = process.stdin.take().ok_or("no input")?;
        let output = BufReader::new(process.stdout.take().ok_or("no output")?);
        let mut helper = Self {
            process,
            input,
            output,
        };
        helper.send(json!({"id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "devpulse-fake-claude", "version": "1"}
        }}))?;
        helper.receive()?;
        helper.send(json!({"method": "notifications/initialized"}))?;
        Ok(helper)
    }

    fn send(&mut self, mut message: Value) -> Outcome<()> {
        message["jsonrpc"] = "2.0".into();
        writeln!(self.input, "{message}")?;
        Ok(())
    }

    fn receive(&mut self) -> Outcome<Value> {
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err("the helper ended".into());
        }
        let mut message: Value = serde_json::from_str(&line)?;
        Ok(message["result"].take())
    }

    fn send_decide(&mut self, id: &str, tool: &str, input: &Value) -> Outcome<()> {
        let arguments = json!({"tool_name": tool, "input": input, "tool_use_id": id});
        self.send(json!({"id": 2, "method": "tools/call",
            "params": {"name": "decide", "arguments": arguments}}))
    }

    /// Asks for an edit and makes it if it is allowed. Returns what was denied.
    fn edit(&mut self, id: &str, new: &str) -> Outcome<Option<Value>> {
        let input = edit_input(new)?;
        self.change(id, "Edit", input, apply_edit)
    }

    fn write(&mut self, id: &str, name: &str, content: &str) -> Outcome<Option<Value>> {
        let file = std::env::current_dir()?.join(name);
        let input = json!({"file_path": file, "content": content});
        self.change(id, "Write", input, |_| Ok(fs::write(&file, content)?))
    }

    fn change(
        &mut self,
        id: &str,
        tool: &str,
        input: Value,
        apply: impl FnOnce(&Value) -> Outcome<()>,
    ) -> Outcome<Option<Value>> {
        use_tool(id, tool, &input);
        self.send_decide(id, tool, &input)?;
        self.decided(id, tool, input, apply)
    }

    /// Waits for the answer to the last request, and makes the change if it is allowed.
    fn decided(
        &mut self,
        id: &str,
        tool: &str,
        input: Value,
        apply: impl FnOnce(&Value) -> Outcome<()>,
    ) -> Outcome<Option<Value>> {
        let result = self.receive()?;
        let reply = result["content"][0]["text"].as_str().ok_or("no decision")?;
        let reply: Value = serde_json::from_str(reply)?;
        if reply["behavior"] == "allow" {
            apply(&input)?;
            tool_result(id, "The file has been updated successfully.", false);
            return Ok(None);
        }
        tool_result(id, reply["message"].as_str().unwrap_or_default(), true);
        Ok(Some(
            json!({"tool_name": tool, "tool_use_id": id, "tool_input": input}),
        ))
    }
}
