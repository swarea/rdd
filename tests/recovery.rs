use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rdd-recovery-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rdd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command.env("RDD_JOURNAL", "off");
    command
}

fn hook(directory: &Path, session: &str, command: &str) -> Child {
    let mut child = rdd()
        .args(["hook", "claude", "--chance", "100", "--state-dir"])
        .arg(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    serde_json::to_writer(
        &mut stdin,
        &json!({
            "hook_event_name": "PostToolUseFailure",
            "tool_name": "Bash",
            "tool_input": { "command": command },
            "session_id": session,
            "tool_use_id": "tool-a",
            "error": "Exit code 101\nerror: fixture test failed"
        }),
    )
    .unwrap();
    stdin.flush().unwrap();
    child
}

#[test]
fn concurrent_deliveries_claim_once_per_session_and_leave_other_sessions_independent() {
    let dir = Scratch::new();
    let ignored = hook(&dir.0, "ignored", "rg no-matches")
        .wait_with_output()
        .unwrap();
    assert!(ignored.status.success() && ignored.stdout.is_empty());
    assert_eq!(dir.0.read_dir().unwrap().count(), 0);
    let same = (0..8)
        .map(|_| hook(&dir.0, "same", "cargo test"))
        .collect::<Vec<_>>();
    let independent = hook(&dir.0, "independent", "cargo test");
    // Both session identities select a guidance sector in the fixed catalog.
    let shared_count = same
        .into_iter()
        .map(emitted_context)
        .filter(|&emitted| emitted)
        .count();
    assert_eq!(shared_count, 1);
    assert!(emitted_context(independent));
    let files = dir
        .0
        .read_dir()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .all(|entry| fs::read(entry.path()).unwrap().len() == 40)
    );
    let duplicate = hook(&dir.0, "same", "cargo test")
        .wait_with_output()
        .unwrap();
    assert!(duplicate.status.success() && duplicate.stdout.is_empty());
}

fn emitted_context(child: Child) -> bool {
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    if output.stdout.is_empty() {
        return false;
    }
    let body: Value = serde_json::from_slice(&output.stdout).unwrap();
    let context = &body["hookSpecificOutput"]["additionalContext"];
    assert!(context.as_str().unwrap().starts_with("RDD recovery / "));
    assert_eq!(body.as_object().unwrap().len(), 1);
    true
}

#[test]
fn wheel_and_composed_startup_replay_the_same_saved_identifiers() {
    let dir = Scratch::new();
    for args in [&["wheel"][..], &["spin", "--strategy-wheel"]] {
        let original = rdd()
            .args(args)
            .args(["--json", "--seed", "42"])
            .output()
            .unwrap();
        assert!(original.status.success(), "{original:?}");
        let path = dir.0.join("proposal.json");
        fs::write(&path, &original.stdout).unwrap();
        let replay = rdd()
            .args(args)
            .args(["--json", "--replay"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(original.stdout, replay.stdout);
        assert!(replay.status.success(), "{replay:?}");

        let mut changed: Value = serde_json::from_slice(&original.stdout).unwrap();
        changed["fingerprint"] = json!("wrong-catalog");
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let rejected = rdd()
            .args(args)
            .args(["--json", "--replay"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(2));
        assert!(rejected.stdout.is_empty());
    }
}

#[test]
fn custom_wheels_accept_weights_and_keep_exact_ids() {
    let dir = Scratch::new();
    let path = dir.0.join("wheel.json");
    fs::write(&path, br#"[{"id":"fast","label":"Try fast","weight":4294967295},{"id":"slow","label":"Try slow"}]"#).unwrap();
    let draw = rdd()
        .args(["wheel", "--json", "--seed", "7", "--sectors"])
        .arg(&path)
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&draw.stdout).unwrap();
    assert_eq!(result["id"], "fast");
    assert!(result["guidance"].is_null());
}
