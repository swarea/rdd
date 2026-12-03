use std::process::{Command, Output};

fn rdd(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rdd"))
        .env("RDD_JOURNAL", "off")
        .args(args)
        .output()
        .expect("RDD should start")
}

#[test]
fn json_is_a_single_replayable_result() {
    let first = rdd(&["--json"]);
    assert!(first.status.success());
    assert!(first.stderr.is_empty());
    let result: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(result["catalog"], "demo");
    assert_eq!(result["applied"], false);
    assert_eq!(
        first.stdout.iter().filter(|&&byte| byte == b'\n').count(),
        1
    );

    let seed = result["seed"].as_str().unwrap();
    assert!(seed.parse::<u64>().is_ok());
    let replay = rdd(&["spin", "--json", "--no-animation", "--seed", seed]);
    assert!(replay.status.success());
    assert_eq!(first.stdout, replay.stdout);
}

#[test]
fn redirected_text_has_no_terminal_sequences() {
    let args = ["--seed", "42"];
    let automatic = rdd(&args);
    let immediate = rdd(&["--no-animation", "--seed", "42"]);
    assert!(automatic.status.success());
    assert!(immediate.status.success());
    assert_eq!(automatic.stdout, immediate.stdout);
    assert!(!automatic.stdout.contains(&0x1b));
    assert!(automatic.stderr.is_empty());
}

#[test]
fn invalid_invocations_report_usage_errors() {
    for args in [
        &["--seed"][..],
        &["--seed", "18446744073709551616"],
        &["--manual"],
        &["launch"],
    ] {
        let output = rdd(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(output.stderr.starts_with(b"rdd: "), "{args:?}");
    }
    let unknown = rdd(&["presentation", "--preview", "--example", "nope"]);
    assert_eq!(unknown.status.code(), Some(2));
    let message = String::from_utf8_lossy(&unknown.stderr);
    assert!(message.contains("deck, strategy-pool") && message.contains("renewal-walk-and-deck"));
}

#[test]
fn named_profiles_are_created_copied_and_listed_without_questions() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().to_str().unwrap();
    let ok = |args: &[&str]| {
        let output = rdd(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    ok(&[
        "configure",
        "pi",
        "--agent-dir",
        dir,
        "--set",
        "effort_policy=\"galton\"",
    ]);
    ok(&[
        "configure",
        "pi",
        "--agent-dir",
        dir,
        "--profile",
        "held",
        "--from",
        "default",
        "--set",
        "draw_every_requests=0",
    ]);
    let held: serde_json::Value =
        serde_json::from_slice(&std::fs::read(scratch.path().join("rdd.held.json")).unwrap())
            .unwrap();
    assert_eq!(
        held,
        serde_json::json!({"effort_policy": "galton", "draw_every_requests": 0})
    );
    // The source is untouched, and a copy never lands on an existing profile.
    assert!(
        !std::fs::read_to_string(scratch.path().join("rdd.json"))
            .unwrap()
            .contains("draw_every")
    );
    let refused = rdd(&[
        "configure",
        "pi",
        "--agent-dir",
        dir,
        "--profile",
        "held",
        "--from",
        "default",
    ]);
    assert_eq!(refused.status.code(), Some(2));
    let list = ok(&["configure", "pi", "--agent-dir", dir, "--list"]);
    assert!(
        list.starts_with("default ") && list.contains("\nheld "),
        "{list}"
    );
    assert!(
        ok(&[
            "configure",
            "pi",
            "--agent-dir",
            dir,
            "--profile",
            "held",
            "--show"
        ])
        .contains("once per session")
    );
    for bad in ["../up", "Held", "a.b"] {
        assert_eq!(
            rdd(&[
                "configure",
                "pi",
                "--agent-dir",
                dir,
                "--profile",
                bad,
                "--show"
            ])
            .status
            .code(),
            Some(2)
        );
    }
}

#[test]
fn codex_profiles_authorize_one_candidate_set_for_a_bridge() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("profiles 한글");
    let dir = dir.to_str().unwrap();
    let configure = [
        "configure",
        "codex",
        "--config-dir",
        dir,
        "--profile",
        "walk",
    ];
    let create = rdd(&[
        &configure[..],
        &[
            "--set",
            r#"models=[{"model":"alpha","capsules":2},{"model":"beta"}]"#,
            "--set",
            "model_deck=true",
            "--set",
            r#"effort_policy="walk""#,
            "--set",
            "draw_every_requests=6",
            "--set",
            "redraw_chance=35",
        ],
    ]
    .concat());
    assert!(create.status.success(), "{create:?}");
    let show = rdd(&[&configure[..], &["--show"]].concat());
    assert!(show.status.success(), "{show:?}");
    let shown = String::from_utf8(show.stdout).unwrap();
    assert!(shown.contains("finite pool of 3 capsules"), "{shown}");
    assert!(shown.contains("walk reasoning effort"), "{shown}");
    assert!(
        shown.contains("holds for 6 requests, then a 35% chance"),
        "{shown}"
    );

    let args = ["codex-live", "--profile", "walk", "--config-dir", dir];
    // With redirected streams a valid profile reaches the terminal check.
    let launch = rdd(&args);
    assert!(String::from_utf8_lossy(&launch.stderr).contains("requires a native terminal"));

    let mixed = rdd(&[&args[..], &["--model", "another"]].concat());
    assert_eq!(mixed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&mixed.stderr).contains("choose --profile or explicit"));

    let bad_edit = rdd(&[&configure[..], &["--set", "model_provider=\"other\""]].concat());
    assert_eq!(bad_edit.status.code(), Some(2));
    let invalid = rdd(&[&configure[..], &["--set", "models=[]"]].concat());
    assert_eq!(invalid.status.code(), Some(2));
    let missing = rdd(&["codex-live", "--config-dir", dir, "--profile", "missing"]);
    assert!(String::from_utf8_lossy(&missing.stderr).contains("rdd.missing.json"));
    assert_eq!(rdd(&args).stderr, launch.stderr);
}
