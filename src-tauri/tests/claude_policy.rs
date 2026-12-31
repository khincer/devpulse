//! Which requests of Claude can be shown to the user completely, against real files.
#![cfg(windows)]
use std::{
    fs,
    os::windows::fs::{OpenOptionsExt, symlink_file},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use chrono::{DateTime, Utc};
use devpulse_core::{
    APPROVAL_DETAIL_LIMIT, ApprovalDetail, ApprovalRisk, EditPlace, UnchangedText,
};
use devpulse_desktop::{
    approval_ipc::ApprovalRequest,
    approval_request::Shown,
    claude_policy::{TargetState, present, still_valid},
};
use serde_json::{Value, json};
use tempfile::TempDir;

const TOOL: &str = "Devpulse does not allow this tool.";
const UNREADABLE: &str = "Devpulse could not read this request.";
const OUTSIDE: &str = "Devpulse only allows files inside the project.";
const PATH: &str = "Devpulse cannot allow this path. Use the full, plain path of the file.";
const LINK: &str = "Devpulse does not allow changes through links or short names.";
const CONTROL: &str = "Devpulse does not allow changes to this file.";
const HIDDEN: &str = "The change contains text that cannot be displayed.";
const TOO_LARGE: &str = "The change is too large to show in full. Make smaller edits.";
const FILE: &str = "Devpulse could not read this file safely.";
const LINES: &str = "Devpulse cannot show how this change treats line breaks.";
const ABSENT: &str = "The text to replace is not in the file exactly as given.";
const AMBIGUOUS: &str =
    "The text to replace is in the file more than once. Include more of the text around it.";

struct Project {
    dir: TempDir,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        Self { dir, root }
    }

    fn outside(&self) -> PathBuf {
        let outside = self.dir.path().canonicalize().unwrap().join("outside");
        fs::create_dir_all(&outside).unwrap();
        outside
    }

    fn add(&self, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let file = self.root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        file
    }

    /// The absolute path as Claude sends it.
    fn path(&self, path: &str) -> String {
        format!("{}\\{path}", plain(&self.root))
    }

    fn present(&self, request: &ApprovalRequest) -> Result<Shown, &'static str> {
        present(&self.root, request, now(), Duration::from_secs(25 * 60))
    }

    #[track_caller]
    fn shows(&self, request: &ApprovalRequest) -> (Shown, ApprovalDetail) {
        let shown = self.present(request).expect("the request can be shown");
        let detail = shown.detail.clone().expect("the change is shown");
        assert_eq!(shown.resources, std::slice::from_ref(&detail.path));
        assert!(still_valid(&self.root, &shown));
        (shown, detail)
    }

    /// Nothing is offered: there is only a reason.
    #[track_caller]
    fn refuses(&self, request: &ApprovalRequest, reason: &str) {
        assert_eq!(self.present(request), Err(reason), "{:?}", request.input);
    }

    fn edit(&self, path: &str, old: &str, new: &str) -> ApprovalRequest {
        edit(&self.path(path), old, new)
    }

    fn write(&self, path: &str, content: &str) -> ApprovalRequest {
        write(&self.path(path), content)
    }
}

fn now() -> DateTime<Utc> {
    "2026-12-30T10:00:00Z".parse().unwrap()
}

fn plain(path: &Path) -> &str {
    path.to_str().unwrap().strip_prefix(r"\\?\").unwrap()
}

fn request(tool: &str, input: Value) -> ApprovalRequest {
    ApprovalRequest {
        tool_name: tool.into(),
        input,
        tool_use_id: "call-1".into(),
    }
}

fn edit(path: &str, old: &str, new: &str) -> ApprovalRequest {
    let input =
        json!({"file_path": path, "old_string": old, "new_string": new, "replace_all": false});
    request("Edit", input)
}

fn edit_all(path: &str, old: &str, new: &str) -> ApprovalRequest {
    let mut request = edit(path, old, new);
    request.input["replace_all"] = true.into();
    request
}

fn write(path: &str, content: &str) -> ApprovalRequest {
    request("Write", json!({"file_path": path, "content": content}))
}

/// `target` must not contain anything that `cmd` expands.
fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J", plain(link), plain(target)])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[test]
fn an_edit_shows_the_whole_change() {
    let project = Project::new();
    project.add("src/Main.rs", "fn a() {}\nfn b() {}\n");
    let (shown, detail) =
        project.shows(&project.edit("src\\Main.rs", "fn a() {}\nfn b", "// \"é\"\tx\nfn c"));
    let expected = ApprovalDetail {
        tool: "Edit".into(),
        path: "src/Main.rs".into(),
        before: Some("fn a() {}\nfn b".into()),
        after: "// \"é\"\tx\nfn c".into(),
        place: Some(EditPlace {
            line: 1,
            matches: 1,
            around: Some(UnchangedText {
                above: String::new(),
                below: "() {}\n".into(),
            }),
        }),
        replace_all: false,
        creates_file: false,
        risks: vec![],
        expires_at: "2026-12-30T10:25:00Z".into(),
    };
    assert_eq!(detail, expected);
    assert_eq!(shown.action, "Edit a file");

    // The name on disk is shown, however Claude spelled it.
    let spelled = project.path("SRC/main.RS").replace('\\', "/");
    let (_, detail) = project.shows(&edit(&spelled, "fn a", "fn z"));
    assert_eq!(detail.path, "src/Main.rs");

    // More text than one line of the simulator can show.
    let long = "x".repeat(20_000);
    let (_, detail) = project.shows(&project.edit("src/Main.rs", "fn a", &long));
    assert_eq!(detail.after, long);
}

#[test]
fn an_edit_shows_where_it_is_and_what_is_around_it() {
    let project = Project::new();
    let lines: String = (1..=9).map(|line| format!("line {line}\n")).collect();
    project.add("a.txt", &lines);
    project.add("windows.txt", lines.replace('\n', "\r\n"));
    let place = |request: &ApprovalRequest| {
        let place = project.shows(request).1.place.unwrap();
        let around = place.around.unwrap();
        (place.line, place.matches, around.above, around.below)
    };
    for file in ["a.txt", "windows.txt"] {
        for (old, line, above, below) in [
            (
                "line 5\n",
                5,
                "line 2\nline 3\nline 4\n",
                "line 6\nline 7\nline 8\n",
            ),
            // Also the rest of a line that is changed in part.
            (
                "5",
                5,
                "line 2\nline 3\nline 4\nline ",
                "\nline 6\nline 7\nline 8\n",
            ),
            (
                "5\nline",
                5,
                "line 2\nline 3\nline 4\nline ",
                " 6\nline 7\nline 8\nline 9\n",
            ),
            ("line 1\n", 1, "", "line 2\nline 3\nline 4\n"),
            ("line 2\n", 2, "line 1\n", "line 3\nline 4\nline 5\n"),
            ("line 9\n", 9, "line 6\nline 7\nline 8\n", ""),
            ("line 8\n", 8, "line 5\nline 6\nline 7\n", "line 9\n"),
        ] {
            let shown = place(&project.edit(file, old, "x"));
            assert_eq!(
                shown,
                (line, 1, above.into(), below.into()),
                "{file}: {old:?}"
            );
        }
        let all = place(&edit_all(&project.path(file), "line", "x"));
        assert_eq!(
            all,
            (1, 9, String::new(), " 1\nline 2\nline 3\nline 4\n".into())
        );
    }
    let whole = project.shows(&project.write("a.txt", "x")).1;
    assert!(whole.place.is_none());
}

#[test]
fn an_edit_is_still_shown_if_the_text_around_it_cannot_be() {
    let project = Project::new();
    let long = "x".repeat(APPROVAL_DETAIL_LIMIT);
    for hidden in ["\u{202e}", "a\u{200b}b", "\u{0}", &long] {
        project.add("a.txt", format!("{hidden}\nstatus: draft\nend\n"));
        let (_, detail) = project.shows(&project.edit("a.txt", "draft", "done"));
        let expected = EditPlace {
            line: 2,
            matches: 1,
            around: None,
        };
        assert!(detail.place == Some(expected));
        // Too far away to matter.
        project.add("a.txt", format!("{hidden}\n1\n2\n3\nstatus: draft\nend\n"));
        let (_, detail) = project.shows(&project.edit("a.txt", "draft", "done"));
        assert!(detail.place.unwrap().around.is_some());
    }
}

#[test]
fn a_shown_change_is_not_in_the_text_that_is_kept() {
    let project = Project::new();
    project.add("a.txt", "secret above\nold-secret\nsecret below");
    let (shown, _) = project.shows(&project.edit("a.txt", "old-secret", "new-secret"));
    let kept = format!("{} {:?} {shown:?}", shown.action, shown.resources);
    assert!(!kept.contains("secret"), "{kept}");
}

#[test]
fn an_edit_of_every_match_says_so() {
    let project = Project::new();
    project.add("a.txt", "one two one\n");
    let path = project.path("a.txt");
    let (shown, detail) = project.shows(&edit_all(&path, "one", "three"));
    assert!(detail.replace_all);
    assert_eq!(detail.risks, [ApprovalRisk::ReplacesAllMatches]);
    assert_eq!(shown.action, "Edit a file, replacing 2 matches");
    let (shown, detail) = project.shows(&edit_all(&path, "two", "three"));
    assert_eq!(detail.risks, [ApprovalRisk::ReplacesAllMatches]);
    assert_eq!(shown.action, "Edit a file");
}

#[test]
fn an_edit_without_one_certain_place_is_refused() {
    let project = Project::new();
    project.add("a.txt", "one two one aaa\n");
    let path = project.path("a.txt");
    project.refuses(&edit(&path, "three", "x"), ABSENT);
    project.refuses(&edit_all(&path, "three", "x"), ABSENT);
    project.refuses(&edit(&path, "one", "x"), AMBIGUOUS);
    // Overlapping matches also leave the place open.
    project.refuses(&edit(&path, "aa", "x"), AMBIGUOUS);
    let empty = "The text to replace is empty. Use Write to create a file.";
    project.refuses(&edit(&path, "", "x"), empty);
    project.refuses(&project.edit("new.txt", "", "x"), empty);
    project.refuses(
        &project.edit("new.txt", "a", "x"),
        "This file does not exist.",
    );
    project.refuses(&edit(&path, "two", "two"), "This edit changes nothing.");
}

#[test]
fn a_new_file_and_a_replaced_file_are_told_apart() {
    let project = Project::new();
    let (shown, detail) = project.shows(&project.write("new/folder/a.txt", "one\ntwo\n"));
    assert!(detail.creates_file);
    assert_eq!(detail.path, "new/folder/a.txt");
    assert_eq!((detail.before, detail.risks), (None, vec![]));
    assert_eq!(detail.after, "one\ntwo\n");
    assert_eq!(shown.target, Some(TargetState::Absent));
    assert_eq!(shown.action, "Create a file");
    assert!(!project.root.join("new").exists());

    for current in ["old\n", ""] {
        project.add("a.txt", current);
        let (shown, detail) = project.shows(&project.write("a.txt", "one\n"));
        assert!(!detail.creates_file);
        assert_eq!(detail.before.as_deref(), Some(current));
        assert_eq!(detail.risks, [ApprovalRisk::ReplacesWholeFile]);
        assert_eq!(shown.action, "Replace a whole file");
        assert!(matches!(shown.target, Some(TargetState::File { .. })));
    }
}

#[test]
fn paths_outside_the_project_are_refused() {
    let project = Project::new();
    project.add("a.txt", "a");
    project.add("long folder name/a.txt", "a");
    fs::create_dir(project.root.with_file_name("project-2")).unwrap();
    let root = plain(&project.root).to_owned();
    let drive = &root[..2];
    let sibling = format!("{root}-2\\a.txt");
    let outside = plain(&project.outside().join("a.txt")).to_owned();
    for path in [
        "",
        "a.txt",
        "\\a.txt",
        "/a.txt",
        "~\\a.txt",
        "file:///a.txt",
        &format!("{drive}a.txt"),
        &format!("{drive}\\a.txt"),
        &sibling,
        &outside,
        &root,
        r"\\server\share\a.txt",
        "//server/share/a.txt",
        &format!(r"\\localhost\{}$\a.txt", &drive[..1]),
        &format!(r"\\?\{root}\a.txt"),
        &format!(r"\\.\{root}\a.txt"),
        &format!(" {root}\\a.txt"),
    ] {
        project.refuses(&write(path, "x"), OUTSIDE);
        project.refuses(&edit(path, "a", "x"), OUTSIDE);
    }
    for path in [
        "",
        ".",
        "..",
        "..\\outside\\a.txt",
        "b\\..\\a.txt",
        ".\\a.txt",
        "b\\\\a.txt",
        "a.txt\\",
        "a.txt:stream",
        "a.txt::$DATA",
        "a.txt.",
        "a.txt ",
        "b.\\a.txt",
        "b \\a.txt",
        "NUL",
        "con.txt",
        "b\\COM1",
        "lpt9.rs",
        "LPT\u{b9}.txt",
        "CONIN$",
        "a?.txt",
        "a\n.txt",
        "LONGFO~1\\a.txt",
        "NEWFIL~1.TXT",
        // Can be stored as a different name that looks the same.
        "cafe\u{301}.txt",
        "\u{212b}.txt",
    ] {
        project.refuses(&project.write(path, "x"), PATH);
        project.refuses(&project.edit(path, "a", "x"), PATH);
    }
    project.refuses(&project.write("a\u{202e}.txt", "x"), HIDDEN);
    let long = vec!["a".repeat(200); 6].join("\\");
    project.refuses(&project.write(&long, "x"), PATH);
}

#[test]
fn a_folder_or_a_file_in_place_of_a_folder_is_refused() {
    let project = Project::new();
    project.add("folder/a.txt", "a");
    project.refuses(&project.write("folder", "x"), FILE);
    project.refuses(&project.edit("folder", "a", "x"), FILE);
    project.refuses(&project.write("folder/a.txt/b.txt", "x"), FILE);
}

#[test]
fn a_root_that_is_not_the_real_folder_is_refused() {
    let project = Project::new();
    project.add("a.txt", "a");
    let link = project.root.with_file_name("link");
    junction(&link, &project.root);
    let through = edit(&format!("{}\\a.txt", plain(&link)), "a", "b");
    let deadline = Duration::from_secs(1);
    assert_eq!(present(&link, &through, now(), deadline), Err(LINK));
    for root in ["", "project", r"\\server\share", "C:"] {
        let given = edit(&format!("{root}\\a.txt"), "a", "b");
        let shown = present(Path::new(root), &given, now(), deadline);
        assert_eq!(shown, Err(OUTSIDE), "{root}");
    }
}

#[test]
fn links_are_refused() {
    let project = Project::new();
    let outside = project.outside();
    let file = outside.join("a.txt");
    fs::write(&file, "a").unwrap();
    let inside = project.add("real/a.txt", "a");

    junction(&project.root.join("out"), &outside);
    junction(&project.root.join("in"), &project.root.join("real"));
    let gone = project.root.join("gone");
    fs::create_dir(&gone).unwrap();
    junction(&project.root.join("dangling"), &gone);
    fs::remove_dir(&gone).unwrap();
    for folder in ["out", "in", "dangling"] {
        for name in ["a.txt", "new.txt", "new/a.txt"] {
            project.refuses(&project.write(&format!("{folder}/{name}"), "x"), LINK);
        }
        project.refuses(&project.write(folder, "x"), LINK);
    }
    project.refuses(&project.edit("out/a.txt", "a", "x"), LINK);

    fs::hard_link(&file, project.root.join("hard.txt")).unwrap();
    project.refuses(&project.edit("hard.txt", "a", "x"), LINK);
    project.refuses(&project.write("hard.txt", "x"), LINK);

    match symlink_file(&inside, project.root.join("soft.txt")) {
        Ok(()) => {
            symlink_file(outside.join("none"), project.root.join("broken.txt")).unwrap();
            for name in ["soft.txt", "broken.txt"] {
                project.refuses(&project.edit(name, "a", "x"), LINK);
                project.refuses(&project.write(name, "x"), LINK);
            }
        }
        Err(error) => println!("skipped the symbolic link: Windows did not create it: {error}"),
    }
    assert_eq!(fs::read_to_string(file).unwrap(), "a");
}

#[test]
fn control_files_are_refused() {
    let project = Project::new();
    for path in [
        ".git",
        ".git/hooks/pre-commit",
        ".GIT/config",
        "sub/.git/config",
        ".claude/settings.json",
        ".Claude/new/a.md",
        ".mcp.json",
        "sub/.MCP.json",
        "CLAUDE.md",
        "docs/claude.MD",
        "CLAUDE.local.md",
        "AGENTS.md",
        "agents.md",
        ".env",
        ".ENV",
        "sub/.env.local",
        "server.pem",
        "a.KEY",
        "a.pfx",
        "id_rsa",
        "ID_RSA.pub",
        "id_ed25519",
        ".npmrc",
        ".netrc",
        "prod.tfstate",
        "prod.TFVARS",
        "terraform.tfstate.backup",
        "sub/Terraform.TFSTATE.1735600000.Backup",
        ".terraform.tfstate.lock.info",
        "prod.tfvars.json",
        "sub/Prod.auto.TfVars.JSON",
        "credentials.json",
        "Credentials-prod.JSON",
        ".env/a.txt",
        "a.P12",
        "id_ecdsa",
        "ID_ECDSA.pub",
        ".pypirc",
        ".git-credentials",
        "home/.aws/credentials",
        ".AWS/Credentials",
        ".codex/config.toml",
        "sub/.Cursor/rules/a.mdc",
        ".gemini/settings.json",
        "GEMINI.md",
        "docs/gemini.md",
        ".vscode/mcp.json",
        "web/.VSCode/MCP.json",
        ".github/copilot-instructions.md",
    ] {
        project.refuses(&project.write(path, "x"), CONTROL);
        project.refuses(&project.edit(path, "a", "x"), CONTROL);
    }
    for path in [
        ".gitignore",
        "environment.md",
        "keys.txt",
        "credentials.md",
        "credentials",
        ".aws/config",
        "aws/credentials",
        "docs/copilot-instructions.md",
        "mcp.json",
        "codex/a.md",
        "tfstate.md",
        "terraform.tfstat",
        "prod.tfvars.md",
        "tfvars.json",
    ] {
        project.shows(&project.write(path, "x"));
    }
}

#[test]
fn other_tools_and_extra_fields_are_refused() {
    let project = Project::new();
    project.add("a.txt", "a");
    let path = project.path("a.txt");
    for tool in [
        "Bash",
        "WebFetch",
        "mcp__x__y",
        "edit",
        "Read",
        "MultiEdit",
        "",
    ] {
        let mut other = edit(&path, "a", "b");
        other.tool_name = tool.into();
        project.refuses(&other, TOOL);
    }
    project.refuses(&ApprovalRequest::unreadable(), TOOL);
    for (tool, input) in [
        (
            "Edit",
            json!({"file_path": path, "old_string": "a", "new_string": "b", "mode": "x"}),
        ),
        ("Edit", json!({"file_path": path, "old_string": "a"})),
        (
            "Edit",
            json!({"file_path": path, "old_string": "a", "new_string": 1}),
        ),
        (
            "Edit",
            json!({"file_path": path, "old_string": "a", "new_string": "b", "replace_all": "yes"}),
        ),
        (
            "Edit",
            json!({"file_path": path, "old_string": "a", "new_string": "b", "replace_all": null}),
        ),
        ("Edit", json!([path, "a", "b", false])),
        (
            "Write",
            json!({"file_path": path, "content": "b", "replace_all": true}),
        ),
        ("Write", json!([path, "b"])),
        ("Write", json!({"content": "b"})),
        ("Write", json!("text")),
        ("Write", Value::Null),
    ] {
        project.refuses(&request(tool, input), UNREADABLE);
    }
    let input = json!({"file_path": path, "old_string": "a", "new_string": "b"});
    assert!(!project.shows(&request("Edit", input)).1.replace_all);
}

#[test]
fn hidden_characters_are_refused() {
    let project = Project::new();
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
        project.add("a.txt", format!("-{text}-"));
        project.refuses(&project.write("new.txt", text), HIDDEN);
        project.refuses(&project.edit("a.txt", "-", text), HIDDEN);
        project.refuses(&project.edit("a.txt", text, "b"), HIDDEN);
        // The current text of a file that would be replaced is shown too.
        project.refuses(&project.write("a.txt", "b"), HIDDEN);
    }
    project.shows(&project.write("new.txt", "\té  日本\n"));
}

#[test]
fn a_change_over_48000_bytes_is_refused_not_shortened() {
    let project = Project::new();
    let half = "é".repeat(APPROVAL_DETAIL_LIMIT / 4);
    project.add("a.txt", &half);
    let (_, detail) = project.shows(&project.write("a.txt", &half));
    assert_eq!(detail.before.unwrap().len() + detail.after.len(), 48_000);
    let more = format!("{half}x");
    project.refuses(&project.write("a.txt", &more), TOO_LARGE);
    project.shows(&project.edit("a.txt", &half, &"x".repeat(24_000)));
    project.refuses(&project.edit("a.txt", &half, &more), TOO_LARGE);
    project.shows(&project.write("new.txt", &"x".repeat(48_000)));
    project.refuses(&project.write("new.txt", &"x".repeat(48_001)), TOO_LARGE);
}

#[test]
fn files_that_run_code_are_marked() {
    let project = Project::new();
    for path in [
        "package.json",
        "web/Package.JSON",
        "a.ps1",
        "a.bat",
        "a.CMD",
        "scripts/a.sh",
        "build.rs",
        "Makefile",
        "makefile",
        "GNUmakefile",
        "a.psm1",
        "a.VBS",
        ".husky/pre-commit",
        "web/.Husky/_/husky.sh",
        ".vscode/tasks.json",
        "web/.VSCode/Tasks.json",
        ".github/workflows/ci.yml",
        ".GitHub/Workflows/ci.yml",
        ".cargo/config.toml",
        "sub/.Cargo/config",
        "vite.config.ts",
        "web/Vitest.Config.MTS",
        "eslint.config.js",
        "a.config.mjs",
        "a.config.cjs",
        "a.config.cts",
        "tests/conftest.py",
        "setup.py",
        ".envrc",
        ".devcontainer/post-create.txt",
        ".devcontainer.json",
        "infra/main.TF",
        ".vscode/settings.json",
        ".vscode/launch.json",
    ] {
        let (_, detail) = project.shows(&project.write(path, "x"));
        assert_eq!(detail.risks, [ApprovalRisk::RunsCode], "{path}");
    }
    for path in [
        "package.json.md",
        "a.sh.txt",
        "rebuild.rs",
        ".github/a.yml",
        "tasks.json",
        "vscode/settings.json",
        "config.ts",
        "vite.config.json",
        "config.toml",
        "a.config/b.ts",
        "main.tf.md",
        "husky/a",
    ] {
        let (_, detail) = project.shows(&project.write(path, "x"));
        assert_eq!(detail.risks, [], "{path}");
    }
    project.add("build.rs", "a a");
    let (_, detail) = project.shows(&edit_all(&project.path("build.rs"), "a", "b"));
    let both = [ApprovalRisk::RunsCode, ApprovalRisk::ReplacesAllMatches];
    assert_eq!(detail.risks, both);
}

/// The conformance suite shows that such a file keeps its line breaks.
#[test]
fn an_edit_of_a_file_with_windows_line_breaks_is_shown() {
    let project = Project::new();
    project.add("a.txt", "one\r\ntwo\r\none\r\n");
    let path = project.path("a.txt");
    for (old, new) in [("two", "2"), ("one\ntwo", "1\n2\n3"), ("two\n", "")] {
        let (_, detail) = project.shows(&edit(&path, old, new));
        assert_eq!((detail.before.as_deref(), &*detail.after), (Some(old), new));
        assert_eq!(detail.risks, []);
    }
    let (shown, _) = project.shows(&edit_all(&path, "one\n", "1\n"));
    assert_eq!(shown.action, "Edit a file, replacing 2 matches");
    project.refuses(&edit(&path, "one\n", "1\n"), AMBIGUOUS);
    project.refuses(&edit(&path, "one\none", "1"), ABSENT);

    // Claude Code notices the line breaks at the start of the file only.
    let late = |length| format!("{}\r\ntwo\r\n", "x".repeat(length));
    project.add("a.txt", late(4094));
    project.shows(&edit(&path, "two", "2\n3"));
    project.add("a.txt", late(4095));
    project.refuses(&edit(&path, "two", "2"), LINES);
}

#[test]
fn line_breaks_that_cannot_be_shown_are_refused() {
    let project = Project::new();
    project.add("windows.txt", "one\r\ntwo\r\n");
    for (old, new) in [("one\r\ntwo", "1"), ("one", "1\r\n"), ("one", "1\r")] {
        project.refuses(&project.edit("windows.txt", old, new), LINES);
    }
    let changed = "Write would change the line breaks of this file. Use Edit.";
    project.refuses(&project.write("windows.txt", "one\n"), changed);
    project.refuses(&project.write("windows.txt", "one\r\n"), LINES);
    project.refuses(&project.write("new.txt", "one\r\n"), LINES);
    // Edit is refused too, so nothing may send Claude there.
    let late = format!("one{}\r\ntwo\r\n", "x".repeat(4096));
    for no_edit in ["one\r\ntwo\n", "one\ntwo\r", "one\r\r\n", "one\r", &late] {
        project.add("mixed.txt", no_edit);
        project.refuses(&project.edit("mixed.txt", "one", "1"), LINES);
        project.refuses(&project.write("mixed.txt", "one"), LINES);
    }
}

/// Claude Code removes them before it asks, except in Markdown, so such a request is not one
/// that the conformance suite has recorded.
#[test]
fn trailing_spaces_are_shown_only_where_they_are_written() {
    let project = Project::new();
    let reason = "Remove the spaces and tabs at the end of lines.";
    for text in ["1 ", "1\t", "1  \n2", "1\n \n2", " "] {
        for path in ["a.txt", "a.rs", "md", "a.md.txt"] {
            project.add(path, "one\n");
            project.refuses(&project.edit(path, "one", text), reason);
            project.refuses(&project.write(path, text), reason);
            project.refuses(&project.write(&format!("new/{path}"), text), reason);
        }
        for path in ["a.md", "a.mdx"] {
            project.add(path, "one\n");
            assert_eq!(
                project.shows(&project.edit(path, "one", text)).1.after,
                text
            );
            assert_eq!(project.shows(&project.write(path, text)).1.after, text);
        }
    }
    project.add("a.txt", "one  \ntwo\n");
    project.shows(&project.edit("a.txt", "one  \n", "\t1 2\n"));
    project.shows(&project.write("a.txt", "one\n"));
}

/// Their names only start like those of devices.
#[test]
fn names_that_resemble_devices_are_allowed() {
    let project = Project::new();
    for path in [
        "comm.rs",
        "comp.ts",
        "comb.py",
        "lpts/a.txt",
        "COM10",
        "console.rs",
    ] {
        project.shows(&project.write(path, "x"));
    }
}

#[test]
fn removed_text_must_include_its_line_break() {
    let project = Project::new();
    let reason = "Include the line break after the removed text, or replace the text around it.";
    for content in ["one two\nthree", "one two\r\nthree"] {
        project.add("a.txt", content);
        project.refuses(&project.edit("a.txt", "two", ""), reason);
        project.refuses(&edit_all(&project.path("a.txt"), "two", ""), reason);
        project.shows(&project.edit("a.txt", "one ", ""));
        project.shows(&project.edit("a.txt", "three", ""));
    }
    project.add("a.txt", "one\ntwo\n");
    project.shows(&project.edit("a.txt", "one\n", ""));
}

#[test]
fn files_that_cannot_be_read_as_plain_text_are_refused() {
    let project = Project::new();
    for content in [
        &b"\xef\xbb\xbfone"[..],
        b"\xff\xfeo\0n\0e\0",
        b"one \xe9",
        &[b'a'; 4 * 1024 * 1024 + 1],
    ] {
        project.add("a.txt", content);
        project.refuses(&project.edit("a.txt", "one", "1"), FILE);
        project.refuses(&project.write("a.txt", "1"), FILE);
    }
}

#[test]
fn a_file_that_another_program_can_change_is_refused() {
    let project = Project::new();
    let file = project.add("a.txt", "one");
    let (shown, _) = project.shows(&project.edit("a.txt", "one", "1"));
    let writer = fs::File::options()
        .write(true)
        .share_mode(7)
        .open(&file)
        .unwrap();
    project.refuses(&project.edit("a.txt", "one", "1"), FILE);
    assert!(!still_valid(&project.root, &shown));
    drop(writer);
    assert!(still_valid(&project.root, &shown));
}

#[test]
fn a_changed_target_is_no_longer_valid() {
    let project = Project::new();
    let file = project.add("src/a.txt", "one");
    let (shown, _) = project.shows(&project.edit("src/a.txt", "one", "1"));
    let valid = || still_valid(&project.root, &shown);

    fs::write(&file, "one more").unwrap();
    assert!(!valid());
    fs::write(&file, "one").unwrap();
    assert!(valid());

    // The same text in another file.
    let other = project.add("src/b.txt", "one");
    fs::rename(&file, project.root.join("old.txt")).unwrap();
    assert!(!valid());
    fs::rename(&other, &file).unwrap();
    assert!(!valid());
    fs::remove_file(&file).unwrap();
    fs::rename(project.root.join("old.txt"), &file).unwrap();
    assert!(valid());

    let link = project.root.join("link.txt");
    fs::hard_link(&file, &link).unwrap();
    assert!(!valid());
    fs::remove_file(link).unwrap();
    assert!(valid());

    // The same file through a link.
    let source = project.root.join("src");
    let moved = project.root.join("moved");
    fs::rename(&source, &moved).unwrap();
    junction(&source, &moved);
    assert!(!valid());
}

#[test]
fn a_new_file_is_valid_only_while_it_is_absent() {
    let project = Project::new();
    let source = project.root.join("src");
    fs::create_dir(&source).unwrap();
    let (shown, _) = project.shows(&project.write("src/new/a.txt", "one"));
    let valid = || still_valid(&project.root, &shown);

    fs::create_dir(source.join("new")).unwrap();
    assert!(valid());
    fs::write(source.join("new/a.txt"), "one").unwrap();
    assert!(!valid());
    fs::remove_dir_all(&source).unwrap();
    assert!(valid());
    junction(&source, &project.outside());
    assert!(!valid());
}

#[test]
fn only_a_request_of_this_policy_can_be_valid() {
    let project = Project::new();
    project.add("a.txt", "one");
    let (shown, _) = project.shows(&project.edit("a.txt", "one", "1"));
    assert!(!still_valid(&project.outside(), &shown));
    for change in [
        |shown: &mut Shown| shown.target = None,
        |shown: &mut Shown| shown.detail = None,
        |shown: &mut Shown| shown.target = Some(TargetState::Absent),
        |shown: &mut Shown| shown.detail.as_mut().unwrap().path = "../project/a.txt".into(),
    ] {
        let mut changed = project.present(&project.edit("a.txt", "one", "1")).unwrap();
        change(&mut changed);
        assert!(!still_valid(&project.root, &changed));
    }
}
