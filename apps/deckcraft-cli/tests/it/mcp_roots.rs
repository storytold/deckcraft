//! `deckcraft-cli mcp` with the automation root flags, run as the real binary.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// The binary, with a settings folder of its own (empty): no window of the machine's is found.
fn bin() -> Command {
    let settings = std::env::temp_dir().join(format!("dc-cli-settings-{}", std::process::id()));
    let mut cmd = Command::new(crate::deckcraft_cli());
    cmd.env("APPDATA", &settings).env("XDG_CONFIG_HOME", &settings);
    cmd
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().unwrap()
}

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dc-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Send `calls` (tool name, arguments) to `deckcraft-cli mcp <args>`; returns whether it exited
/// cleanly, its stderr, and the stdout lines after `initialize`, one per call.
fn mcp_session(args: &[&str], calls: &[(&str, Value)]) -> (bool, String, Vec<Value>) {
    let mut child = bin().arg("mcp").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18"}}}}"#).unwrap();
        for (i, (name, arguments)) in calls.iter().enumerate() {
            let call = serde_json::json!({"jsonrpc": "2.0", "id": i + 2, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
            writeln!(stdin, "{call}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let replies = stdout.lines().skip(1).map(|l| serde_json::from_str(l).unwrap()).collect();
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned(), replies)
}

fn text(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn mcp_automation_roots_confine_the_server() {
    let base = tmpdir("roots");
    let (work, elsewhere) = (base.join("work"), base.join("elsewhere"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(work.join("in.txt"), "Inside text").unwrap();
    std::fs::write(elsewhere.join("secret.txt"), "TOP SECRET").unwrap();
    let work_s = work.to_str().unwrap();
    let secret = elsewhere.join("secret.txt").to_str().unwrap().to_string();

    // Both spellings of the flags; inside works, outside is refused with a readable message.
    let read_flag = format!("--automation-read-root={work_s}");
    let calls = [
        ("open_presentation", serde_json::json!({"path": work.join("in.txt").to_str().unwrap()})),
        ("open_presentation", serde_json::json!({"path": secret})),
        ("save_presentation", serde_json::json!({"path": work.join("saved.deckcraft").to_str().unwrap()})),
        ("save_presentation", serde_json::json!({"path": elsewhere.join("saved.deckcraft").to_str().unwrap()})),
    ];
    let (success, stderr, replies) = mcp_session(&[&read_flag, "--automation-write-root", work_s], &calls);
    assert!(success, "{stderr}");
    assert!(stderr.contains("files confined"), "{stderr}");
    assert_eq!(replies[0]["result"]["isError"], false, "{}", replies[0]);
    assert_eq!(replies[1]["result"]["isError"], true);
    assert!(text(&replies[1]).contains("outside the read root"), "{}", text(&replies[1]));
    assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
    assert!(work.join("saved.deckcraft").exists());
    assert_eq!(replies[3]["result"]["isError"], true);
    assert!(text(&replies[3]).contains("outside the write root"), "{}", text(&replies[3]));
    assert!(!elsewhere.join("saved.deckcraft").exists());

    // A headless session keeps to the roots too.
    let (success, stderr, replies) = mcp_session(&["--headless", &read_flag, "--automation-write-root", work_s], &calls[1..2]);
    assert!(success, "{stderr}");
    assert!(text(&replies[0]).contains("outside the read root"), "{}", text(&replies[0]));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn mcp_accepts_multiple_read_and_write_roots() {
    let base = tmpdir("multiple-roots");
    let read1 = base.join("read1");
    let read2 = base.join("read2");
    let write1 = base.join("write1");
    let write2 = base.join("write2");
    for dir in [&read1, &read2, &write1, &write2] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (input1, input2) = (read1.join("one.txt"), read2.join("two.txt"));
    std::fs::write(&input1, "one").unwrap();
    std::fs::write(&input2, "two").unwrap();
    let (output1, output2) = (write1.join("one.deckcraft"), write2.join("two.deckcraft"));
    let args = [
        "--automation-read-root".to_owned(),
        read1.to_string_lossy().into_owned(),
        format!("--automation-read-root={}", read2.display()),
        "--automation-write-root".to_owned(),
        write1.to_string_lossy().into_owned(),
        format!("--automation-write-root={}", write2.display()),
    ];
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let calls = [
        ("open_presentation", serde_json::json!({"path": input1})),
        ("open_presentation", serde_json::json!({"path": input2})),
        ("save_presentation", serde_json::json!({"path": output1})),
        ("save_presentation", serde_json::json!({"path": output2})),
    ];
    let (success, stderr, replies) = mcp_session(&args, &calls);
    assert!(success, "{stderr}");
    for reply in &replies {
        assert_eq!(reply["result"]["isError"], false, "{reply}");
    }
    assert!(output1.exists());
    assert!(output2.exists());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn mcp_automation_root_flags_are_checked_up_front() {
    let base = tmpdir("roots-args");
    let dir = base.to_str().unwrap();
    let missing = base.join("missing");
    let fails = |args: &[&str], needle: &str| {
        let mut full = vec!["mcp"];
        full.extend_from_slice(args);
        let o = run(&full);
        assert!(!o.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(err.contains(needle), "{args:?}: {err}");
    };
    // Each flag may be given more than once.
    let out =
        run(&["mcp", "--automation-read-root", dir, "--automation-read-root", dir, "--automation-write-root", dir, "--automation-write-root", dir]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    fails(&["--automation-read-root"], "needs a folder");
    fails(&["--automation-write-root", "--sample"], "needs a folder");
    fails(&["--automation-read-root", missing.to_str().unwrap()], "cannot open the automation read root");
    fails(&["--automation-write-root="], "needs a non-empty folder");
    // A file is not a folder.
    std::fs::write(base.join("f.txt"), "x").unwrap();
    fails(&["--automation-write-root", base.join("f.txt").to_str().unwrap()], "cannot open the automation write root");
    let _ = std::fs::remove_dir_all(base);
}

/// Rule 18: plain `mcp` refuses to start without both roots, whatever the window's agent settings
/// are; `--connect PORT` needs none of its own but refuses a port no window takes agents on, and
/// says why. `--when-closed` is for plain `mcp`'s open window only.
#[test]
fn mcp_refuses_without_roots_and_connect_without_a_window() {
    let fails = |args: &[&str], why: &str| {
        let mut full = vec!["mcp"];
        full.extend_from_slice(args);
        let out = run(&full);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains(why), "{args:?}: {err}");
        err
    };
    fails(&["--when-closed", "later"], "--when-closed must be launch, headless or error");
    fails(&["--when-closed", "launch", "--headless"], "--when-closed is for the open window");
    fails(&["--when-closed=error", "--sample"], "--when-closed is for the open window");
    fails(&["--headless", "--connect", "7979"], "give one of them");

    let dir = tmpdir("no-roots");
    let dir = dir.to_str().unwrap();
    let rootless: [&[&str]; 6] =
        [&[], &["--headless"], &["--sample"], &["--when-closed", "launch"], &["--automation-read-root", dir], &["--automation-write-root", dir]];
    for args in rootless {
        let err = fails(args, "needs folders to keep to");
        assert!(err.contains("--automation-read-root") && err.contains("--automation-write-root"), "{args:?}: {err}");
    }

    fails(&["--connect", "127.0.0.1:1"], "expected the port");
    let err = fails(&["--connect", "7979"], "no DeckCraft window takes agents");
    assert!(err.contains("--control"), "{err}");
    fails(&["--connect", "7979", "--automation-read-root", dir, "--automation-write-root", dir], "no DeckCraft window takes agents");
}
