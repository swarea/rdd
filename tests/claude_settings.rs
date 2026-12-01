use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn rdd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command
        .env("RDD_JOURNAL", "off")
        .env_remove("CLAUDE_CODE_SUBAGENT_MODEL_FORCE");
    command
}

fn integrate(settings: &Path, action: &str) -> Output {
    rdd()
        .args(["integrate", "claude", action, "--settings"])
        .arg(settings)
        .output()
        .unwrap()
}

fn keys(value: &Value) -> Vec<String> {
    value.as_object().unwrap().keys().cloned().collect()
}

fn commands(settings: &Value, event: &str) -> Vec<String> {
    settings["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().unwrap())
        .map(|handler| handler["command"].as_str().unwrap().to_owned())
        .collect()
}

fn hook(arguments: &[&str], profile: &Path, event: &Value) -> Output {
    let mut child = rdd()
        .args(["hook"])
        .args(arguments)
        .arg("--profile")
        .arg(profile)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A native profile may exit before reading the event.
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(event.to_string().as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn installer_owns_only_profile_hooks_and_preserves_user_settings() {
    let scratch = tempfile::tempdir().unwrap();
    let settings = scratch.path().join("settings.json");
    let original = json!({
        "model": "sonnet",
        "hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo user"}]}
            ],
            "Stop": [{"hooks": [{"type": "command", "command": "echo stop"}]}]
        },
        "env": {"A": "1"}
    });
    fs::write(&settings, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

    for _ in 0..2 {
        let output = integrate(&settings, "enable");
        assert!(output.status.success(), "{output:?}");
    }
    let installed: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(keys(&installed), ["model", "hooks", "env"]);
    let pre = commands(&installed, "PreToolUse");
    assert_eq!(pre[0], "echo user");
    assert_eq!(pre.len(), 2);
    assert!(pre[1].ends_with(&format!(
        " hook claude-delegate --profile '{}'",
        scratch.path().join("rdd.json").display()
    )));
    assert_eq!(commands(&installed, "PostToolUseFailure").len(), 1);
    let status = String::from_utf8(integrate(&settings, "status").stdout).unwrap();
    assert!(status.contains("hooks installed") && status.contains("Subagents stay native"));
    assert!(!status.contains("another RDD build"));

    assert!(integrate(&settings, "disable").status.success());
    let removed: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(removed, original);
    assert_eq!(keys(&removed), keys(&original));
    assert_eq!(keys(&removed["hooks"]), ["PreToolUse", "Stop"]);

    // A settings file without hooks gets them and loses them cleanly.
    let empty = scratch.path().join("empty.json");
    assert!(integrate(&empty, "enable").status.success());
    assert!(integrate(&empty, "disable").status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&empty).unwrap()).unwrap(),
        json!({})
    );

    fs::write(&settings, "[]").unwrap();
    assert_eq!(integrate(&settings, "enable").status.code(), Some(2));
    assert_eq!(fs::read(&settings).unwrap(), b"[]");
}

#[test]
fn installed_hooks_follow_the_profile_and_fail_open() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let spawn = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Agent",
        "session_id": "session", "tool_use_id": "toolu_child",
        "tool_input": {"subagent_type": "reviewer", "prompt": "Review", "model": "opus"}
    });

    // Without a profile, subagents stay native.
    let native = hook(&["claude-delegate"], &profile, &spawn);
    assert!(native.status.success() && native.stdout.is_empty());

    fs::write(
        &profile,
        r#"{"delegation":"recursive","models":[{"model":"haiku","efforts":["low","high"]}]}"#,
    )
    .unwrap();
    let drawn = hook(&["claude-delegate"], &profile, &spawn);
    let drawn: Value = serde_json::from_slice(&drawn.stdout).unwrap();
    let input = &drawn["hookSpecificOutput"]["updatedInput"];
    assert_eq!(input["model"], "haiku");
    assert!(["low", "high"].contains(&input["effort"].as_str().unwrap()));
    assert_eq!(input["prompt"], "Review");

    // Recovery stays off until the profile sets a chance.
    let failure = json!({
        "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
        "session_id": "session", "tool_use_id": "toolu_fail",
        "tool_input": {"command": "cargo test"},
        "error": "Exit code 101\nerror: test failed"
    });
    let off = hook(&["claude"], &profile, &failure);
    assert!(off.status.success() && off.stdout.is_empty());

    fs::write(
        &profile,
        r#"{"delegation":"recursive","models":[{"model":"fable","efforts":["xhigh"]}]}"#,
    )
    .unwrap();
    let drawn = hook(&["claude-delegate"], &profile, &spawn);
    let drawn: Value = serde_json::from_slice(&drawn.stdout).unwrap();
    assert_eq!(
        drawn["hookSpecificOutput"]["updatedInput"]["model"],
        "fable"
    );
    assert_eq!(
        drawn["hookSpecificOutput"]["updatedInput"]["effort"],
        "xhigh"
    );

    for invalid in [
        r#"{"delegation":"recursive","models":[{"model":"gpt"}]}"#,
        r#"{"delegation":"recursive","models":[{"model":"sonnet","efforts":["auto"]}]}"#,
        r#"{"recovery_chance":101}"#,
        r#"{"unknown":true}"#,
    ] {
        fs::write(&profile, invalid).unwrap();
        let output = hook(&["claude-delegate"], &profile, &spawn);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("rdd hook"));
    }
}
