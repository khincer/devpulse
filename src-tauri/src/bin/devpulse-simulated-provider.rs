//! Stands in for a command-line provider. It asks for approval through the same helper, and
//! can only edit one file in the folder it was started in.
#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match simulator::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => {
            // Losing the permission helper ends a run with an error, as the real CLI documents.
            simulator::result("error_during_execution", true);
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Devpulse simulator is available only on Windows.");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
mod simulator {
    use devpulse_desktop::{
        approval_mcp::{PIPE_VARIABLE, RUN_VARIABLE},
        simulated_provider::{
            Launch, SIMULATED_CONTENT, SIMULATED_FILE, Scenario, TALKATIVE_LINES,
        },
    };
    use serde_json::{Value, json};
    use std::{
        error::Error,
        fs::OpenOptions,
        io::{BufRead, BufReader, Read, Write},
        os::windows::fs::OpenOptionsExt,
        process::{Child, ChildStdin, ChildStdout, Command, Stdio},
        thread::sleep,
        time::Duration,
    };

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, SYNCHRONIZE,
    };

    type Outcome<T> = Result<T, Box<dyn Error>>;

    /// Long enough for Devpulse to show the request first.
    const WAITING: Duration = Duration::from_millis(700);

    pub fn result(subtype: &str, is_error: bool) {
        println!(
            "{}",
            json!({"type": "result", "subtype": subtype, "is_error": is_error,
                "terminal_reason": if is_error { "error" } else { "completed" },
                "usage": {"input_tokens": 0, "output_tokens": 0}, "total_cost_usd": 0})
        );
    }

    pub fn run() -> Outcome<()> {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let launch: Launch = serde_json::from_str(&line)?;
        if launch.prompt.trim().is_empty() {
            return Err("no prompt".into());
        }
        let mut helper = Helper::start(&launch)?;
        println!("{}", json!({"type": "system", "subtype": "init"}));
        let text = format!("This is a simulation. It will ask to edit {SIMULATED_FILE}.");
        say(json!({"type": "text", "text": text}));
        let edit = |new: &str| json!({"file_path": SIMULATED_FILE, "old_string": SIMULATED_CONTENT, "new_string": new});
        let reviewed = edit("status: reviewed\n");
        match launch.scenario {
            Scenario::Normal => helper.apply("Edit", reviewed)?,
            Scenario::DuplicateRequest => {
                helper.apply("Edit", reviewed)?;
                helper.apply("Edit", edit("status: published\n"))?;
            }
            Scenario::OversizedRequest => helper.apply("Edit", edit(&"x".repeat(5000)))?,
            Scenario::ShellTool => helper.apply("Bash", json!({"command": "never run"}))?,
            Scenario::MalformedRequest => {
                let allowed = helper.decide(json!({"tool_name": "Edit", "input": reviewed}))?;
                change(allowed, &reviewed)?;
            }
            Scenario::CrashWhileWaiting => {
                helper.send_decide(arguments("Edit", &reviewed))?;
                sleep(WAITING);
                std::process::exit(3);
            }
            Scenario::HelperLost => {
                helper.send_decide(arguments("Edit", &reviewed))?;
                sleep(WAITING);
                helper.process.kill()?;
                let allowed = helper.decision()?;
                change(allowed, &reviewed)?;
            }
            Scenario::UnconfirmedAnswer => read_without_confirming(&launch, &reviewed)?,
            Scenario::ServingLost => {
                helper.apply("Edit", reviewed)?;
                sleep(WAITING);
            }
            Scenario::Talkative => {
                for line in 0..TALKATIVE_LINES {
                    let text = format!("{line} {}", "x".repeat(1000));
                    say(json!({"type": "text", "text": text}));
                }
            }
            Scenario::Stall | Scenario::HangStart | Scenario::HangLaunch => loop {
                sleep(Duration::from_secs(60));
            },
        }
        result("success", false);
        Ok(())
    }

    fn say(block: Value) {
        println!(
            "{}",
            json!({"type": "assistant", "message": {"content": [block]}})
        );
    }

    fn arguments(tool: &str, input: &Value) -> Value {
        json!({"tool_name": tool, "input": input, "tool_use_id": "simulated-call-1"})
    }

    /// Takes the helper's place on the pipe, and hangs up instead of confirming the answer.
    fn read_without_confirming(launch: &Launch, input: &Value) -> Outcome<()> {
        let mut pipe = OpenOptions::new()
            .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .open(&launch.pipe)?;
        let request =
            json!({"version": 1, "run_id": launch.run_id, "request": arguments("Edit", input)})
                .to_string();
        pipe.write_all(&u32::try_from(request.len())?.to_be_bytes())?;
        pipe.write_all(request.as_bytes())?;
        let mut length = [0; 4];
        pipe.read_exact(&mut length)?;
        pipe.read_exact(&mut vec![0; u32::from_be_bytes(length) as usize])?;
        Ok(())
    }

    /// Makes the change that was asked for, if it was allowed.
    fn change(allowed: bool, input: &Value) -> Outcome<()> {
        if allowed {
            let text = |key: &str| input[key].as_str().ok_or("not an edit");
            let content = std::fs::read_to_string(SIMULATED_FILE)?;
            let edited = content.replacen(text("old_string")?, text("new_string")?, 1);
            std::fs::write(SIMULATED_FILE, edited)?;
        }
        Ok(())
    }

    struct Helper {
        process: Child,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
    }

    impl Helper {
        fn start(launch: &Launch) -> Outcome<Self> {
            let mut process = Command::new(&launch.helper)
                .env(PIPE_VARIABLE, &launch.pipe)
                .env(RUN_VARIABLE, launch.run_id.to_string())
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
                "clientInfo": {"name": "devpulse-simulated-provider", "version": "1"}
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

        fn send_decide(&mut self, arguments: Value) -> Outcome<()> {
            self.send(json!({"id": 2, "method": "tools/call",
                "params": {"name": "decide", "arguments": arguments}}))
        }

        fn decision(&mut self) -> Outcome<bool> {
            let result = self.receive()?;
            let reply = result["content"][0]["text"].as_str().ok_or("no decision")?;
            Ok(serde_json::from_str::<Value>(reply)?["behavior"] == "allow")
        }

        fn decide(&mut self, arguments: Value) -> Outcome<bool> {
            self.send_decide(arguments)?;
            self.decision()
        }

        fn apply(&mut self, tool: &str, input: Value) -> Outcome<()> {
            let request = arguments(tool, &input);
            let id = request["tool_use_id"].clone();
            say(json!({"type": "tool_use", "id": id, "name": tool, "input": input}));
            let allowed = self.decide(request)?;
            change(allowed, &input)?;
            let result = json!({"type": "tool_result", "tool_use_id": id, "is_error": !allowed});
            println!(
                "{}",
                json!({"type": "user", "message": {"content": [result]}})
            );
            Ok(())
        }
    }
}
