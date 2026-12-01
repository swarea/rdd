use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn event() -> Value {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Agent",
        "session_id": "session",
        "tool_use_id": "toolu_create",
        "agent_id": "parent-agent",
        "tool_input": {
            "subagent_type": "reviewer",
            "prompt": "Review the API.",
            "description": "Review the API",
            "run_in_background": true,
            "isolation": "worktree",
            "model": "opus",
            "effort": "max",
        }
    })
}

fn deliver(event: &Value, candidates: &[&str], force: bool) -> Option<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command
        .env("RDD_JOURNAL", "off")
        .args(["hook", "claude-delegate"])
        .env_remove("CLAUDE_CODE_SUBAGENT_MODEL_FORCE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if force {
        command.env("CLAUDE_CODE_SUBAGENT_MODEL_FORCE", "1");
    }
    for candidate in candidates {
        command.args(["--candidate", candidate]);
    }
    let mut child = command.spawn().unwrap();
    // Native force exits without reading the hook payload.
    let result = child
        .stdin
        .take()
        .unwrap()
        .write_all(event.to_string().as_bytes());
    if !force {
        result.unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    (!output.stdout.is_empty()).then(|| serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn delegation_replay_changes_only_managed_settings_and_preserves_permission_checks() {
    let event = event();
    let candidates = ["sonnet/low", "haiku/medium", "sonnet/high"];
    let response = deliver(&event, &candidates, false).unwrap();
    let hook = &response["hookSpecificOutput"];
    let updated = &hook["updatedInput"];
    assert_eq!(hook["hookEventName"], "PreToolUse");
    assert_eq!(hook.as_object().unwrap().len(), 2);
    let model = updated["model"].as_str().unwrap();
    let effort = updated["effort"].as_str().unwrap();
    assert!(candidates.contains(&format!("{model}/{effort}").as_str()));
    let mut expected = event["tool_input"].clone();
    expected["model"] = updated["model"].clone();
    expected["effort"] = updated["effort"].clone();
    assert_eq!(*updated, expected);
    let reordered = ["haiku/medium", "sonnet/high", "sonnet/low", "sonnet/low"];
    assert_eq!(deliver(&event, &reordered, false), Some(response));
    let native_effort = deliver(&event, &["haiku"], false).unwrap();
    assert_eq!(
        native_effort["hookSpecificOutput"]["updatedInput"]["effort"],
        "max"
    );
}

#[test]
fn delegation_leaves_resumes_forks_teams_and_forced_models_native() {
    let mut payload = event();
    let candidates = ["haiku"];
    assert_eq!(deliver(&payload, &candidates, true), None);
    payload["tool_name"] = json!("SendMessage");
    assert_eq!(deliver(&payload, &candidates, false), None);
    for field in ["resume", "fork", "team_name"] {
        let mut payload = event();
        payload["tool_input"][field] = json!("existing");
        assert_eq!(deliver(&payload, &candidates, false), None);
    }
    let mut payload = event();
    payload["tool_input"]
        .as_object_mut()
        .unwrap()
        .remove("subagent_type");
    assert_eq!(deliver(&payload, &candidates, false), None);
}

#[test]
fn invalid_hook_configuration_cannot_block_the_native_tool_call() {
    for options in [
        &["--candidate", "haiku", "--candidate", "haiku/low"][..],
        &["--candidate", "unsupported"][..],
        &["--candidate"][..],
        &["--unknown"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_rdd"))
            .env("RDD_JOURNAL", "off")
            .args(["hook", "claude-delegate"])
            .args(options)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("rdd hook:"));
    }
}
