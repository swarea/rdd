use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn rdd(state: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command
        .env("RDD_STATE_DIR", state)
        .env_remove("RDD_JOURNAL")
        .env_remove("CLAUDE_CODE_SUBAGENT_MODEL_FORCE");
    command
}

fn send(mut command: Command, input: &Value) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn journal(state: &Path) -> Vec<Value> {
    std::fs::read_to_string(state.join("decisions.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn pi_record(session: &str) -> Value {
    json!({
        "v": 1, "time_ms": 0, "host": "pi", "event": "request", "session": session,
        "state": "configured", "instrument": "reels",
        "dimensions": [
            {"name": "effort", "labels": ["low", "high"], "selected": 1},
            {"name": "strategy", "labels": ["Direct", "Careful"], "selected": 0}
        ],
        "selection": {"provider": "fix", "model": "alpha", "effort": "high", "strategy": "Direct"},
        "seed": "7"
    })
}

#[test]
fn hooks_record_the_presented_decision_without_task_content() {
    let state = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir().unwrap();
    let mut command = rdd(state.path());
    command
        .args(["hook", "claude", "--chance", "100", "--state-dir"])
        .arg(recovery.path());
    let failure = json!({
        "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
        "session_id": "session-a", "tool_use_id": "toolu_fail",
        "tool_input": {"command": "cargo test --secret-marker"},
        "error": "Exit code 101\nerror: test failed"
    });
    assert!(send(command, &failure).status.success());

    let mut command = rdd(state.path());
    command.args([
        "hook",
        "claude-delegate",
        "--candidate",
        "haiku/low",
        "--candidate",
        "sonnet/high",
        "--candidate",
        "sonnet/low",
    ]);
    let spawn = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Agent",
        "session_id": "session-a", "tool_use_id": "toolu_child", "agent_id": "parent",
        "tool_input": {"subagent_type": "reviewer", "prompt": "secret task text"}
    });
    let response = send(command, &spawn);
    let response: Value = serde_json::from_slice(&response.stdout).unwrap();
    let updated = &response["hookSpecificOutput"]["updatedInput"];

    let records = journal(state.path());
    assert_eq!(records.len(), 2);
    let wheel = &records[0];
    assert_eq!(
        (&wheel["host"], &wheel["event"], &wheel["instrument"]),
        (&json!("claude"), &json!("recovery"), &json!("wheel"))
    );
    let sector = &wheel["dimensions"][0];
    let index = sector["selected"].as_u64().unwrap() as usize;
    assert_eq!(
        sector["weights"].as_array().unwrap().len(),
        sector["labels"].as_array().unwrap().len()
    );
    assert!(index < sector["labels"].as_array().unwrap().len());
    let declined = wheel["selection"]["outcome"] == "continue";
    assert_eq!(
        wheel["state"],
        if declined { "declined" } else { "advised" }
    );
    // The percentile roll that activated the wheel is part of the record.
    assert_eq!(wheel["roll"]["faces"], 100);
    assert_eq!(wheel["roll"]["threshold"], 100);
    assert!((1..=100).contains(&wheel["roll"]["values"][0].as_u64().unwrap()));

    // The recorded reels select exactly the settings sent to the host.
    let child = &records[1];
    assert_eq!(
        (&child["event"], &child["parent"]),
        (&json!("delegation"), &json!("parent"))
    );
    assert_eq!(child["selection"]["model"], updated["model"]);
    assert_eq!(child["selection"]["effort"], updated["effort"]);
    let model = &child["dimensions"][0];
    assert_eq!(model["labels"], json!(["haiku", "sonnet"]));
    assert_eq!(
        model["labels"][model["selected"].as_u64().unwrap() as usize],
        updated["model"]
    );

    let text = std::fs::read_to_string(state.path().join("decisions.jsonl")).unwrap();
    assert!(!text.contains("secret"));
}

#[test]
fn integrations_submit_validated_records_concurrently() {
    let state = tempfile::tempdir().unwrap();
    let mut children = (0..16)
        .map(|_| {
            rdd(state.path())
                .arg("__record")
                .stdin(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    for (index, child) in children.iter_mut().enumerate() {
        let record = pi_record(&format!("session-{index}"));
        child
            .stdin
            .take()
            .unwrap()
            .write_all(record.to_string().as_bytes())
            .unwrap();
    }
    let failures = children
        .into_iter()
        .enumerate()
        .filter_map(|(index, child)| {
            let output = child.wait_with_output().unwrap();
            (!output.status.success()).then(|| {
                format!(
                    "session-{index} ({}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                )
            })
        })
        .collect::<Vec<_>>();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let records = journal(state.path());
    let mut sessions = records
        .iter()
        .map(|record| record["session"].as_str().unwrap())
        .collect::<Vec<_>>();
    sessions.sort_unstable();
    let mut expected = (0..16).map(|i| format!("session-{i}")).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(sessions, expected);
    assert!(
        records
            .iter()
            .all(|record| record["time_ms"].as_u64() > Some(0))
    );

    let mut invalid = pi_record("session-x");
    invalid["dimensions"][0]["selected"] = json!(2);
    let mut command = rdd(state.path());
    command.arg("__record");
    assert_eq!(send(command, &invalid).status.code(), Some(2));
    let mut command = rdd(state.path());
    command.arg("__record").env("RDD_JOURNAL", "off");
    assert!(send(command, &pi_record("session-y")).status.success());
    assert_eq!(journal(state.path()).len(), 16);
}

#[test]
fn integrations_report_sustained_contention_and_can_record_after_release() {
    use fs4::fs_std::FileExt;
    use std::fs::File;
    use std::time::{Duration, Instant};

    let state = tempfile::tempdir().unwrap();
    let lock = File::create(state.path().join("decisions.lock")).unwrap();
    FileExt::lock_exclusive(&lock).unwrap();
    let start = Instant::now();
    let mut command = rdd(state.path());
    command.arg("__record");
    let output = send(command, &pi_record("contended"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("journal lock remained busy"),
        "{output:?}"
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(start.elapsed() >= Duration::from_millis(750));
    assert!(journal(state.path()).is_empty());

    FileExt::unlock(&lock).unwrap();
    let mut command = rdd(state.path());
    command.arg("__record");
    let output = send(command, &pi_record("recovered"));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(journal(state.path())[0]["session"], "recovered");
}

#[test]
fn integrations_report_an_unavailable_journal_lock() {
    let state = tempfile::tempdir().unwrap();
    std::fs::create_dir(state.path().join("decisions.lock")).unwrap();
    let mut command = rdd(state.path());
    command.arg("__record");
    let output = send(command, &pi_record("unavailable"));
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("could not open journal lock"),
        "{output:?}"
    );
}

#[test]
fn watch_streams_records_committed_after_it_starts() {
    let state = tempfile::tempdir().unwrap();
    let mut command = rdd(state.path());
    command.arg("__record");
    assert!(send(command, &pi_record("before")).status.success());

    let mut watch = rdd(state.path())
        .args(["watch", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(watch.stdout.take().unwrap()).lines();
    // Keep committing until the observer reports one, without assuming its
    // startup time. Everything it streams must postdate its start.
    let state_dir = state.path().to_owned();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = std::sync::Arc::clone(&done);
    let writer = std::thread::spawn(move || {
        for index in 0..50 {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let mut command = rdd(&state_dir);
            command.arg("__record");
            send(command, &pi_record(&format!("after-{index}")));
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    let line: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert!(line["session"].as_str().unwrap().starts_with("after-"));
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    watch.kill().unwrap();
    watch.wait().unwrap();
    writer.join().unwrap();
}

#[test]
fn recovery_records_rolls_that_do_not_activate_without_responding() {
    let state = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir().unwrap();
    let mut responses = 0;
    for index in 0..40 {
        let chance = if index < 30 { "1" } else { "0" };
        let mut command = rdd(state.path());
        command
            .args(["hook", "claude", "--chance", chance, "--state-dir"])
            .arg(recovery.path());
        let failure = json!({
            "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
            "session_id": format!("session-{index}"), "tool_use_id": format!("toolu_{index}"),
            "tool_input": {"command": "cargo test"},
            "error": "Exit code 101\nerror: test failed"
        });
        responses += usize::from(!send(command, &failure).stdout.is_empty());
    }
    let records = journal(state.path());
    // A chance of 0 draws nothing, so only the 30 rolls at 1% are recorded.
    assert_eq!(records.len(), 30);
    for record in &records {
        assert_eq!(record["roll"]["threshold"], 1);
        if record["roll"]["values"][0] != 1 {
            assert_eq!(record["state"], "declined");
            assert_eq!(record["instrument"], "dice");
            assert!(record.get("dimensions").is_none());
        }
    }
    let activated = records
        .iter()
        .filter(|record| record["roll"]["values"][0] == 1)
        .count();
    assert!(responses <= activated);
}

#[test]
fn activated_recovery_within_a_cooldown_is_recorded_as_limited() {
    let state = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir().unwrap();
    let deliver = |tool: &str| {
        let mut command = rdd(state.path());
        command
            .args(["hook", "claude", "--chance", "100", "--state-dir"])
            .arg(recovery.path());
        let failure = json!({
            "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
            "session_id": "one-session", "tool_use_id": tool,
            "tool_input": {"command": "cargo test"},
            "error": "Exit code 101\nerror: test failed"
        });
        send(command, &failure)
    };
    deliver("toolu_first");
    // The same event delivered again is not a new decision.
    assert!(deliver("toolu_first").stdout.is_empty());
    assert!(deliver("toolu_second").stdout.is_empty());
    let records = journal(state.path());
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["instrument"], "wheel");
    assert_eq!(
        (&records[1]["state"], &records[1]["instrument"]),
        (&json!("limited"), &json!("dice"))
    );
    assert!(records[1]["roll"]["values"][0].as_u64().unwrap() <= 100);
}
