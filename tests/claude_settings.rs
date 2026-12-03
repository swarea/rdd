use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn rdd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command
        .env("RDD_JOURNAL", "off")
        .env_remove("CLAUDE_CODE_SUBAGENT_MODEL_FORCE")
        .env_remove("RDD_CLAUDE_PAUSED_SESSION")
        .env_remove("RDD_CLAUDE_PROFILE")
        .env_remove("RDD_PROFILE");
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
    hook_process(rdd(), arguments, profile, event)
}

fn hook_process(mut command: Command, arguments: &[&str], profile: &Path, event: &Value) -> Output {
    let mut child = command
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
fn pause_suppresses_delegation_only_for_the_native_session() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    fs::write(
        &profile,
        r#"{"delegation":"recursive","models":[{"model":"haiku"}]}"#,
    )
    .unwrap();
    for (session, paused) in [("active", false), ("paused", true)] {
        let event = json!({
            "hook_event_name":"PreToolUse", "tool_name":"Agent",
            "session_id":session, "tool_use_id":"toolu_child",
            "tool_input":{"subagent_type":"reviewer","prompt":"Review fixture"}
        });
        let mut command = rdd();
        command.env("RDD_CLAUDE_PAUSED_SESSION", "paused");
        let result = hook_process(command, &["claude-delegate"], &profile, &event);
        assert!(result.status.success());
        assert_eq!(result.stdout.is_empty(), paused);
    }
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

#[test]
fn request_module_is_listed_beside_other_plugins_and_removed_alone() {
    let scratch = tempfile::tempdir().unwrap();
    let settings = scratch.path().join("settings.json");
    let other = if cfg!(windows) {
        "C:\\other-plugin"
    } else {
        "/opt/other-plugin"
    };
    fs::write(
        &settings,
        serde_json::to_vec(&json!({"env": {"CLAUDE_CODE_PLUGIN_DIRS": other, "A": "1"}})).unwrap(),
    )
    .unwrap();
    let folder = scratch.path().join("rdd-plugin");
    for _ in 0..2 {
        assert!(integrate(&settings, "enable").status.success());
    }
    let installed: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    let dirs = installed["env"]["CLAUDE_CODE_PLUGIN_DIRS"]
        .as_str()
        .unwrap();
    let listed = std::env::split_paths(dirs).collect::<Vec<_>>();
    assert_eq!(listed, [std::path::PathBuf::from(other), folder.clone()]);
    let module = fs::read_to_string(folder.join("hooks").join("register.ts")).unwrap();
    assert!(module.starts_with("// Managed by rdd integrate claude\n"));
    assert!(module.contains("__claude-draw") && !module.contains(r#"program: "", profile: """#));

    assert!(integrate(&settings, "disable").status.success());
    let removed: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        removed["env"],
        json!({"CLAUDE_CODE_PLUGIN_DIRS": other, "A": "1"})
    );
    assert!(!folder.exists());

    // A folder RDD did not write is never replaced.
    fs::create_dir_all(folder.join("hooks")).unwrap();
    fs::write(folder.join("hooks").join("register.ts"), "user module").unwrap();
    assert_eq!(integrate(&settings, "enable").status.code(), Some(2));
    assert_eq!(
        fs::read(folder.join("hooks").join("register.ts")).unwrap(),
        b"user module"
    );
}

#[test]
fn request_draws_follow_the_profile() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let draw = || rdd().arg("__claude-draw").arg(&profile).output().unwrap();
    assert_eq!(
        String::from_utf8(draw().stdout).unwrap().trim(),
        "\"native\""
    );
    fs::write(
        &profile,
        r#"{"requests":"sample","models":[{"model":"haiku","efforts":["low","high"]},{"model":"sonnet"}]}"#,
    )
    .unwrap();
    for _ in 0..20 {
        let value: Value = serde_json::from_slice(&draw().stdout).unwrap();
        match value["model"].as_str().unwrap() {
            "haiku" => assert!(["low", "high"].contains(&value["effort"].as_str().unwrap())),
            "sonnet" => assert_eq!(value["effort"], Value::Null),
            other => panic!("{other}"),
        }
    }
    fs::write(&profile, r#"{"requests":"sample"}"#).unwrap();
    assert_eq!(draw().status.code(), Some(2));
}

#[test]
fn request_scope_and_native_effort_limit_apply_before_the_hold() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let request = |input: Value| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &input).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    fs::write(
        &profile,
        r#"{"models":[{"model":"gateway/sonnet","efforts":["low","max"]}],"draw_every_requests":0}"#,
    )
    .unwrap();
    assert_eq!(request(json!({"force":false})), "native");
    let fresh = request(json!({
        "force":true,
        "max_effort":"medium",
        "requests_since":1,
        "retained":{"model":"gateway/sonnet","effort":"max"}
    }));
    assert_eq!(fresh["model"], "gateway/sonnet");
    assert_eq!(fresh["effort"], "low");
    assert_eq!(
        request(json!({
            "force":true,
            "max_effort":"medium",
            "requests_since":1,
            "retained":{"model":"gateway/sonnet","effort":"low"}
        })),
        Value::Null
    );

    fs::write(
        &profile,
        r#"{"models":[{"model":"gateway/sonnet","efforts":["low","medium","max"]}],
        "draw_every_requests":0,"effort_every_requests":2}"#,
    )
    .unwrap();
    let mut held = json!({
        "force":true,
        "max_effort":"medium",
        "requests_since":7,
        "effort_requests_since":1,
        "retained":{"model":"gateway/sonnet","effort":"low"}
    });
    assert_eq!(request(held.clone()), Value::Null);
    held["effort_requests_since"] = json!(2);
    let scheduled = request(held.clone());
    assert_eq!(scheduled["held"], true);
    assert_eq!(
        scheduled["dimensions"][0]["labels"],
        json!(["low", "medium"])
    );

    held["effort_requests_since"] = json!(1);
    held["retained"]["effort"] = json!("max");
    let capped = request(held);
    assert_eq!(capped["held"], true);
    assert_eq!(capped["dimensions"][0]["labels"], json!(["low", "medium"]));
}

#[test]
fn request_strategies_are_opt_in_and_dealt_from_a_deck() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let draw = |mut input: Value| {
        input["force"] = json!(false);
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // An invalid profile ends the sampler before it reads the request.
        let _ = serde_json::to_writer(child.stdin.take().unwrap(), &input);
        child.wait_with_output().unwrap()
    };
    let answer = |input: Value| {
        let out = draw(input);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let models = r#""requests":"sample","models":[{"model":"sonnet"},{"model":"haiku"}]"#;

    // Without the opt-in, no strategy is drawn even when the module can send one.
    fs::write(&profile, format!("{{{models}}}")).unwrap();
    let plain = answer(json!({"strategy":true}));
    assert!(plain.get("strategy").is_none());
    fs::write(&profile, format!(r#"{{{models},"strategy_deck":true}}"#)).unwrap();
    assert!(!draw(json!({})).status.success());

    // A deck of three cards deals each once before any repeats.
    fs::write(
        &profile,
        format!(
            r#"{{{models},"request_strategies":true,"strategy_deck":true,"strategies":[
            {{"name":"Tests","guidance":"Write the test first."}},
            {{"name":"Sketch","guidance":"Sketch the change."}},
            {{"name":"Read","guidance":"Read the module."}}]}}"#
        ),
    )
    .unwrap();
    let mut dealt: Vec<String> = Vec::new();
    for round in 0..3 {
        let fresh = answer(json!({"strategy":true,"dealt":dealt}));
        let name = fresh["strategy"]["name"].as_str().unwrap().to_owned();
        assert!(!dealt.contains(&name), "{name} dealt twice");
        assert!(!fresh["strategy"]["guidance"].as_str().unwrap().is_empty());
        let card = fresh["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|dimension| dimension["name"] == "deck")
            .unwrap()
            .clone();
        assert_eq!(card["labels"].as_array().unwrap().len(), 3 - round);
        dealt = serde_json::from_value(fresh["dealt"].clone()).unwrap();
    }
    // The third card completes the cycle, and the deck is shuffled again.
    assert!(dealt.is_empty());
    // A turn that cannot carry guidance draws no card.
    assert!(answer(json!({"strategy":false})).get("strategy").is_none());
    // A held draw keeps its card only while the profile still offers it.
    let hold = |strategy: &str| {
        answer(json!({"strategy":true,"requests_since":1,
            "retained":{"model":"sonnet","effort":null,"strategy":strategy}}))
    };
    fs::write(
        &profile,
        format!(
            r#"{{{models},"request_strategies":true,"draw_every_requests":0,"strategies":[
            {{"name":"Tests","guidance":"Write the test first."}}]}}"#
        ),
    )
    .unwrap();
    // The held card keeps its current guidance without a new card.
    let kept = hold("Tests");
    assert_eq!(kept["held"], true);
    assert_eq!(kept["strategy"]["guidance"], "Write the test first.");
    assert!(kept.get("dimensions").is_none());
    // A retired card, or a held draw that carried none, gets a new card
    // while the model and effort stay.
    let replaced = hold("Retired");
    assert_eq!(replaced["held"], true);
    assert_eq!(replaced["strategy"]["name"], "Tests");
    assert!(replaced.get("model").is_none());
    assert_eq!(replaced["dimensions"][0]["name"], "strategy");
    let none = answer(json!({"strategy":true,"requests_since":1,
        "retained":{"model":"sonnet","effort":null}}));
    assert_eq!(none["strategy"]["name"], "Tests");
    // Without guidance to send, a hold stays a plain hold.
    assert_eq!(
        answer(json!({"strategy":false,"requests_since":1,
            "retained":{"model":"sonnet","effort":null,"strategy":"Tests"}})),
        Value::Null
    );
    fs::write(
        &profile,
        format!(
            r#"{{{models},"request_strategies":true,"draw_every_requests":0,
        "strategy_deck":true,"strategy_every_requests":2,"strategies":[
        {{"name":"Tests","guidance":"Write the test first."}},
        {{"name":"Sketch","guidance":"Sketch the change."}}]}}"#
        ),
    )
    .unwrap();
    let mut request = json!({"strategy":true,"requests_since":4,"strategy_requests_since":1,
        "dealt":["Tests"],"retained":{"model":"sonnet","effort":null,"strategy":"Tests"}});
    let kept = answer(request.clone());
    assert_eq!(kept["strategy"]["name"], "Tests");
    assert!(kept.get("dealt").is_none());
    request["strategy_requests_since"] = json!(2);
    let fresh = answer(request);
    assert_eq!(fresh["strategy"]["name"], "Sketch");
    assert_eq!(fresh["dimensions"][0]["name"], "deck");

    // Dealing every request keeps the model but never the card.
    fs::write(
        &profile,
        format!(
            r#"{{{models},"request_strategies":true,"strategy_draws":"every_request",
            "draw_every_requests":0,"strategy_deck":true,"strategies":[
            {{"name":"Tests","guidance":"Write the test first."}},
            {{"name":"Sketch","guidance":"Sketch the change."}}]}}"#
        ),
    )
    .unwrap();
    let dealt = hold("Tests");
    assert_eq!(dealt["held"], true);
    assert_eq!(dealt["dimensions"][0]["name"], "deck");
    fs::write(
        &profile,
        format!(r#"{{{models},"strategy_draws":"every_request"}}"#),
    )
    .unwrap();
    assert!(!draw(json!({})).status.success());
}

/// Claude Code loads a module only when `$` is passed to functions declared
/// at the top of its file. A closure that receives it stops the module.
#[test]
fn the_request_module_passes_its_context_only_to_top_level_functions() {
    let source = include_str!("../integrations/claude.ts");
    let mut callees = Vec::new();
    for (index, _) in source.match_indices('$') {
        let after = source[index + 1..].chars().next();
        if !matches!(after, Some(',' | ')')) {
            continue;
        }
        // Walk back to the call's opening parenthesis and its name.
        let before = &source[..index];
        let Some(open) = before.rfind('(') else {
            continue;
        };
        if before[open + 1..].contains([')', '{', ';']) {
            continue;
        }
        let name: String = before[..open]
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        // Parameter lists such as `async ($, e, next) =>` declare `$`.
        if name.is_empty() || name == "async" || name == "function" {
            continue;
        }
        callees.push(name);
    }
    assert!(!callees.is_empty());
    for name in callees {
        assert!(
            source.contains(&format!("\nfunction {name}("))
                || source.contains(&format!("\nasync function {name}(")),
            "{name} receives $ but is not a top-level function"
        );
    }
}

#[test]
fn galton_requests_order_efforts_from_low_to_max_under_the_native_cap() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        &profile,
        r#"{"requests":"sample","effort_policy":"galton",
            "models":[{"model":"sonnet","efforts":["max","low","high","medium"]}]}"#,
    )
    .unwrap();
    let draw = |cap: Option<&str>| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(
            child.stdin.take().unwrap(),
            &json!({"force": false, "max_effort": cap}),
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let mut counts = std::collections::BTreeMap::<String, u32>::new();
    for _ in 0..240 {
        let value = draw(None);
        let reel = value["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "effort")
            .unwrap()
            .clone();
        assert_eq!(reel["labels"], json!(["low", "medium", "high", "max"]));
        let path = reel["path"].as_str().unwrap();
        assert_eq!(
            path.matches('R').count() as u64,
            reel["selected"].as_u64().unwrap()
        );
        assert_eq!(
            reel["labels"][reel["selected"].as_u64().unwrap() as usize],
            value["effort"]
        );
        *counts
            .entry(value["effort"].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    // 1:3:3:1 over low, medium, high, max.
    assert!(counts["medium"] + counts["high"] > 150, "{counts:?}");
    // The native cap removes candidates before the board is built.
    let capped = draw(Some("medium"));
    let reel = capped["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "effort")
        .unwrap()
        .clone();
    assert_eq!(reel["labels"], json!(["low", "medium"]));
    assert_eq!(reel["path"].as_str().unwrap().len(), 1);
}

#[test]
fn a_held_claude_model_draws_its_effort_under_the_native_cap() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    fs::write(
        &profile,
        r#"{"requests":"sample","draw_every_requests":0,"effort_draws":"every_request",
            "models":[{"model":"sonnet","efforts":["low","high","max"]},{"model":"haiku"}]}"#,
    )
    .unwrap();
    let draw = |input: Value| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = serde_json::to_writer(child.stdin.take().unwrap(), &input);
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let held = json!({"force":false,"requests_since":1,"max_effort":"high",
        "retained":{"model":"sonnet","effort":"high"}});
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let value = draw(held.clone());
        assert_eq!(value["held"], true);
        assert!(value.get("model").is_none());
        // The native cap leaves low and high.
        let effort = value["effort"].as_str().unwrap().to_owned();
        assert!(effort == "low" || effort == "high", "{effort}");
        assert_eq!(value["dimensions"][0]["name"], "effort");
        seen.insert(effort);
    }
    assert_eq!(seen.len(), 2);
    // A model the pool no longer offers ends the hold.
    let gone = draw(json!({"force":false,"requests_since":1,
        "retained":{"model":"opus","effort":"high"}}));
    assert!(gone.get("held").is_none() && gone["model"].is_string());
}

#[test]
fn hooks_use_the_profile_their_conversation_chose() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    fs::write(&profile, r#"{"delegation":"native"}"#).unwrap();
    fs::write(
        scratch.path().join("rdd.small.json"),
        r#"{"delegation":"recursive","models":[{"model":"haiku"}]}"#,
    )
    .unwrap();
    let spawn = |session: &str| {
        json!({
            "hook_event_name": "PreToolUse", "tool_name": "Agent",
            "session_id": session, "tool_use_id": "toolu_child",
            "tool_input": {"subagent_type": "reviewer", "prompt": "Review", "model": "opus"}
        })
    };
    let model = |output: Output| {
        assert!(output.status.success(), "{output:?}");
        (!output.stdout.is_empty()).then(|| {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap();
            value["hookSpecificOutput"]["updatedInput"]["model"].clone()
        })
    };
    // Chosen in conversation "a": only "a" uses it.
    let mut chosen = rdd();
    chosen.env("RDD_CLAUDE_PROFILE", "a=small");
    assert_eq!(
        model(hook_process(
            chosen,
            &["claude-delegate"],
            &profile,
            &spawn("a")
        )),
        Some(json!("haiku"))
    );
    let mut other = rdd();
    other.env("RDD_CLAUDE_PROFILE", "a=small");
    assert_eq!(
        model(hook_process(
            other,
            &["claude-delegate"],
            &profile,
            &spawn("b")
        )),
        None
    );
    // A launch profile applies to every conversation; a choice overrides it.
    let mut launched = rdd();
    launched.env("RDD_PROFILE", "small");
    assert_eq!(
        model(hook_process(
            launched,
            &["claude-delegate"],
            &profile,
            &spawn("b")
        )),
        Some(json!("haiku"))
    );
    let mut back = rdd();
    back.env("RDD_PROFILE", "small")
        .env("RDD_CLAUDE_PROFILE", "b=default");
    assert_eq!(
        model(hook_process(
            back,
            &["claude-delegate"],
            &profile,
            &spawn("b")
        )),
        None
    );
    // A chosen profile that is gone fails open with a reason, never the default.
    let mut missing = rdd();
    missing.env("RDD_CLAUDE_PROFILE", "a=gone");
    let output = hook_process(missing, &["claude-delegate"], &profile, &spawn("a"));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("rdd.gone.json"),
        "{output:?}"
    );
    // The journal records the subagent as unmanaged.
    let state = tempfile::tempdir().unwrap();
    let mut journaled = rdd();
    journaled
        .env_remove("RDD_JOURNAL")
        .env("RDD_STATE_DIR", state.path())
        .env("RDD_CLAUDE_PROFILE", "a=gone");
    hook_process(journaled, &["claude-delegate"], &profile, &spawn("a"));
    let journal = fs::read_to_string(state.path().join("decisions.jsonl")).unwrap();
    assert!(
        journal.contains(r#""event":"delegation""#) && journal.contains(r#""state":"unmanaged""#),
        "{journal}"
    );
    // Names never reach another path.
    let mut escape = rdd();
    escape.env("RDD_CLAUDE_PROFILE", "a=../x");
    let output = hook_process(escape, &["claude-delegate"], &profile, &spawn("a"));
    assert!(output.stdout.is_empty() && !output.stderr.is_empty());
}

#[test]
fn a_large_claude_model_pool_can_reach_its_last_capsule() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let models = ["a", "b", "c", "d"].map(|letter| format!("fixture-{}", letter.repeat(96)));
    fs::write(
        &profile,
        json!({
            "requests": "sample", "model_deck": true,
            "models": models.iter().map(|model| json!({"model": model, "capsules": 12})).collect::<Vec<_>>(),
        })
        .to_string(),
    )
    .unwrap();
    let used = models
        .iter()
        .flat_map(|model| std::iter::repeat_n(model, 12))
        .take(47)
        .collect::<Vec<_>>();
    let mut child = rdd()
        .arg("__claude-draw")
        .arg(profile)
        .arg("--session-policy")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"force": false, "models_used": used})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let answer: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(answer["model"], models[3]);
    assert_eq!(answer["models_used"], json!([]));
}

#[test]
fn claude_code_requests_deal_models_from_a_pool_and_subagents_draw_by_weight() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let request = |input: Value| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &input).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    fs::write(
        &profile,
        r#"{"requests":"sample","delegation":"recursive","model_deck":true,
            "models":[{"model":"haiku","capsules":1},{"model":"sonnet","capsules":3}]}"#,
    )
    .unwrap();
    for _ in 0..10 {
        let mut used = json!([]);
        let mut drawn = Vec::new();
        for _ in 0..4 {
            let answer = request(json!({"force": false, "models_used": used}));
            drawn.push(answer["model"].as_str().unwrap().to_owned());
            let pool = answer["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == "model")
                .unwrap()
                .clone();
            assert_eq!(pool["capsules"], json!([1, 3]));
            used = answer["models_used"].clone();
        }
        drawn.sort();
        assert_eq!(drawn, ["haiku", "sonnet", "sonnet", "sonnet"]);
    }
    // A held model takes no capsule and leaves the pool state alone.
    fs::write(
        &profile,
        r#"{"requests":"sample","delegation":"recursive","model_deck":true,"draw_every_requests":0,
            "models":[{"model":"haiku","capsules":1},{"model":"sonnet","capsules":3}]}"#,
    )
    .unwrap();
    let held = request(json!({"force": false, "requests_since": 1,
        "retained": {"model": "haiku", "effort": null}, "models_used": ["haiku"]}));
    assert!(
        held.is_null() || held.get("models_used").is_none(),
        "{held}"
    );
    // The subagent hook keeps no pool and draws by weight.
    let spawn = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Agent",
        "session_id": "s", "tool_use_id": "toolu_child",
        "tool_input": {"subagent_type": "reviewer", "prompt": "Review"}
    });
    let out = hook(&["claude-delegate"], &profile, &spawn);
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        ["haiku", "sonnet"].contains(
            &value["hookSpecificOutput"]["updatedInput"]["model"]
                .as_str()
                .unwrap()
        )
    );
}

#[test]
fn claude_requests_walk_from_the_retained_effort_in_claude_order() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let draw = |request: Value| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &request).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    for rules in [
        r#""draw_every_requests":0,"effort_draws":"every_request","#,
        "",
    ] {
        std::fs::write(
            &profile,
            format!(
                r#"{{"requests":"sample","effort_policy":"walk",{rules}
                    "models":[{{"model":"sonnet","efforts":["max","low","high"]}}]}}"#
            ),
        )
        .unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..30 {
            let value = draw(json!({
                "force": false, "requests_since": 1,
                "retained": {"model": "sonnet", "effort": "high", "strategy": null}
            }));
            let reel = value["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == "effort")
                .unwrap()
                .clone();
            // Claude Code's order, low to max; the walk starts at high.
            assert_eq!(reel["labels"], json!(["low", "high", "max"]));
            assert_eq!(reel["from"], json!(1));
            let effort = value["effort"].as_str().unwrap();
            assert!(["low", "max"].contains(&effort), "{value}");
            assert_eq!(reel["path"], if effort == "max" { "R" } else { "L" });
            seen.insert(effort.to_owned());
        }
        assert_eq!(seen.len(), 2);
    }
}

#[test]
fn claude_requests_meet_a_renewal_gate_once_their_hold_lapses() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        &profile,
        r#"{"requests":"sample","redraw_chance":50,
            "models":[{"model":"sonnet","efforts":["low","high"]},{"model":"opus","efforts":["high"]}]}"#,
    )
    .unwrap();
    let draw = |request: Value| {
        let mut child = rdd()
            .arg("__claude-draw")
            .arg(&profile)
            .arg("--session-policy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &request).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let (mut kept, mut redrawn) = (0, 0);
    for _ in 0..60 {
        let value = draw(json!({
            "force": false, "requests_since": 1,
            "retained": {"model": "sonnet", "effort": "low", "strategy": null}
        }));
        let gate = &value["dimensions"][0];
        assert_eq!(gate["name"], "renewal", "{value}");
        let face = gate["roll"].as_u64().unwrap();
        assert_eq!(gate["selected"], json!(u64::from(face <= 50)));
        if face <= 50 {
            assert!(value["model"].is_string() && value.get("held").is_none());
            redrawn += 1;
        } else {
            assert_eq!(value["held"], true);
            kept += 1;
        }
    }
    assert!(kept > 10 && redrawn > 10, "kept {kept}, redrawn {redrawn}");
}
