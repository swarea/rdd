#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const CODEX: &str = r#"#!/bin/sh
for flag do
    if [ "$flag" = app-server ]; then
        printf '%s\0' "$PWD" "$@" > "$RDD_FIXTURE/discovery"
        printf '%s\n' "$$" > "$RDD_FIXTURE/pid"
        case "$RDD_CASE" in
            hold) exec sleep 60 ;;
            fail) IFS= read -r initialize; exit 8 ;;
        esac
        IFS= read -r initialize || exit 8
        printf '%s\n' '{"id":1,"result":{}}'
        IFS= read -r initialized || exit 8
        IFS= read -r page || exit 8
        printf '%s\n' "$page" > "$RDD_FIXTURE/model-list"
        case "$RDD_CASE" in
            empty)
                printf '%s\n' '{"id":2,"result":{"data":[],"nextCursor":null}}'
                exit ;;
            repeated)
                printf '%s\n' '{"id":2,"result":{"data":[],"nextCursor":"next"}}'
                IFS= read -r page || exit 8
                printf '%s\n' '{"id":3,"result":{"data":[],"nextCursor":"next"}}'
                exit ;;
        esac
        printf '%s\n' '{"method":"ignored/notification","params":{}}'
        printf '%s\n' '{"id":2,"result":{"data":[{"model":"zeta","displayName":"Long Zeta 漢字","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"high"},{"reasoningEffort":"low"}],"defaultReasoningEffort":"low"},{"model":"hidden","displayName":"Hidden","hidden":true,"supportedReasoningEfforts":[],"defaultReasoningEffort":"low"}],"nextCursor":"next"}}'
        IFS= read -r page || exit 8
        case "$page" in *'"cursor":"next"'*) ;; *) exit 8 ;; esac
        if [ "$RDD_CASE" = vanish ]; then
            rm "$0" || exit 8
        fi
        printf '%s\n' '{"id":3,"result":{"data":[{"model":"alpha","displayName":"Alpha","hidden":false,"supportedReasoningEfforts":[],"defaultReasoningEffort":null}],"nextCursor":null}}'
        IFS= read -r next
        exit
    fi
done
printf '%s\0' "$PWD" "$@" > "$RDD_FIXTURE/launched"
exit 23
"#;

const OTHER: &str = r#"#!/bin/sh
printf '%s\0' "$PWD" "$@" > "$RDD_FIXTURE/launched"
printf '%s\0' "$CLAUDE_CODE_SUBAGENT_MODEL" "$CLAUDE_CODE_SUBAGENT_MODEL_FORCE" "$CLAUDE_CODE_EFFORT_LEVEL" > "$RDD_FIXTURE/delegation"
exit 23
"#;

struct Fixture(PathBuf);

#[test]
fn a_fixed_strategy_keeps_model_selection_variable() {
    let fixture = Fixture::new();
    let picks = (0..12)
        .map(|seed| {
            let draw = fixture.draw(&[
                "run",
                "claude",
                "--model",
                "haiku",
                "--model",
                "sonnet",
                "--strategy",
                "direct",
                "--seed",
                &seed.to_string(),
            ]);
            assert_eq!(draw["strategy"], "Direct");
            draw["model"].as_str().unwrap().to_owned()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(picks, ["haiku".to_owned(), "sonnet".to_owned()].into());
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rdd-native-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(fs::canonicalize(path).unwrap());
        for (name, script) in [("codex", CODEX), ("claude", OTHER), ("opencode", OTHER)] {
            let executable = fixture.0.join(name);
            fs::write(&executable, script).unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fixture
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
        command.env("RDD_JOURNAL", "off");
        let path = std::env::join_paths(
            std::iter::once(self.0.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        command
            .current_dir(&self.0)
            .env("PATH", path)
            .env("RDD_FIXTURE", &self.0);
        command
    }

    fn draw(&self, args: &[&str]) -> Value {
        let output = self
            .command()
            .args(args)
            .args(["--dry-run", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn arguments(&self, file: &str) -> Vec<OsString> {
        let bytes = fs::read(self.0.join(file)).unwrap();
        bytes
            .strip_suffix(&[0])
            .unwrap()
            .split(|&byte| byte == 0)
            .map(|part| OsString::from_vec(part.to_vec()))
            .collect()
    }

    fn pid(&self) -> libc::pid_t {
        fs::read_to_string(self.0.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn assert_catalog_reaped(&self) {
        assert_eq!(unsafe { libc::kill(self.pid(), 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_launch(output: &Output) {
    assert_eq!(output.status.code(), Some(23), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("RDD / Launch request"));
}

#[test]
fn resumes_catalog_pages_and_launches_codex_with_the_selected_pair() {
    let fixture = Fixture::new();
    let base = [
        "run",
        "codex",
        "--prompt",
        "-keep this task",
        "--headless",
        "--seed",
        "42",
    ];
    let configured =
        fixture.draw(&[base.as_slice(), &["--model", "zeta", "--effort", "high"]].concat());
    assert_eq!(configured["model"], "zeta");
    assert_eq!(configured["effort"], "high");
    assert_eq!(configured["default_effort"], "low");
    assert_eq!(configured["applied"], false);
    assert_catalog_source(&configured, "advertised");

    let inherited = fixture.draw(&[base.as_slice(), &["--model", "alpha"]].concat());
    assert!(inherited["effort"].is_null());
    assert_ne!(inherited["fingerprint"], configured["fingerprint"]);
    let invalid = fixture
        .command()
        .args(base)
        .args(["--dry-run", "--model", "hidden"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));

    let child_dir = fixture.0.join("nested");
    fs::create_dir(&child_dir).unwrap();
    let result = fixture
        .command()
        .args(base)
        .args([
            "--model",
            "zeta",
            "--effort",
            "high",
            "--",
            "--config",
            "model_provider=fixture",
            "--cd",
            "nested",
            "--sandbox",
            "read-only",
            "--config",
            "approval_policy=\"on-request\"",
            "--ephemeral",
        ])
        .output()
        .unwrap();
    assert_launch(&result);
    let discovery = fixture.arguments("discovery");
    assert_eq!(discovery[0], child_dir);
    assert!(discovery.iter().any(|arg| arg == "model_provider=fixture"));
    let list: Value =
        serde_json::from_slice(&fs::read(fixture.0.join("model-list")).unwrap()).unwrap();
    assert_eq!(list["params"]["modelProvider"], "fixture");
    let args = fixture.arguments("launched");
    assert_eq!(args[0], fixture.0);
    assert_eq!(args[1], "exec");
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--sandbox" && pair[1] == "read-only")
    );
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--model" && pair[1] == "zeta")
    );
    assert!(
        args.iter()
            .any(|arg| arg == "model_reasoning_effort=\"high\"")
    );
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--config" && pair[1] == "approval_policy=\"on-request\"")
    );
    assert!(
        discovery
            .iter()
            .any(|arg| arg == "approval_policy=\"on-request\"")
    );
    let prompt = args.last().unwrap().to_str().unwrap();
    assert!(prompt.starts_with("-keep this task\n\nRDD approach"));
    fixture.assert_catalog_reaped();
}

fn assert_catalog_source(draw: &Value, source: &str) {
    assert_eq!(draw["source"], source);
    assert!(draw["fingerprint"].as_str().unwrap().starts_with("sha256:"));
}

#[test]
fn resumes_an_exact_native_session_and_passes_only_the_new_request() {
    let fixture = Fixture::new();
    let session = "a96dd6c2-344f-41d2-a9f7-1e4cb4ba0983";
    for harness in ["codex", "claude"] {
        let model = if harness == "codex" { "zeta" } else { "sonnet" };
        let result = fixture
            .command()
            .args([
                "run",
                harness,
                "--resume",
                session,
                "--prompt",
                "-continue this",
                "--model",
                model,
                "--effort",
                "high",
            ])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(23), "{result:?}");
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains("RDD / Resume request"));
        let args = fixture.arguments("launched");
        assert_eq!(args[0], fixture.0);
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--model" && pair[1] == model)
        );
        if harness == "codex" {
            assert_eq!(args[1], "exec");
            let tail = &args[args.len() - 4..];
            assert_eq!(&tail[..3], ["resume", "--", session].map(OsString::from));
            assert!(
                tail[3]
                    .to_str()
                    .unwrap()
                    .starts_with("-continue this\n\nRDD approach for this request")
            );
            assert!(
                args.iter()
                    .any(|arg| arg == "model_reasoning_effort=\"high\"")
            );
        } else {
            assert_eq!(args[1], "--print");
            assert!(
                args.windows(2)
                    .any(|pair| pair[0] == "--resume" && pair[1] == session)
            );
            assert!(
                args.windows(2)
                    .any(|pair| pair[0] == "--effort" && pair[1] == "high")
            );
            assert!(args.windows(2).any(|pair| {
                pair[0] == "--append-system-prompt"
                    && pair[1]
                        .to_str()
                        .unwrap()
                        .starts_with("RDD approach for this request")
            }));
            assert_eq!(args.last().unwrap(), "-continue this");
        }
    }
}

#[test]
fn rejects_ambiguous_or_conflicting_resume_requests_before_discovery() {
    let fixture = Fixture::new();
    let session = "a96dd6c2-344f-41d2-a9f7-1e4cb4ba0983";
    for (harness, id, native) in [
        ("codex,claude", session, &[][..]),
        ("opencode", session, &[][..]),
        ("codex", "--last", &[][..]),
        ("codex", "old-project", &[][..]),
        ("codex", session, &["--", "--ephemeral"][..]),
        ("claude", session, &["--", "--no-session-persistence"][..]),
    ] {
        let result = fixture
            .command()
            .args(["run", harness, "--resume", id, "--prompt", "continue"])
            .args(native)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(!fixture.0.join("discovery").exists());
        assert!(!fixture.0.join("launched").exists());
    }
}

#[test]
fn claude_inheritance_uses_the_accepted_model_and_explicit_effort() {
    let fixture = Fixture::new();
    let output = fixture
        .command()
        .args([
            "run",
            "claude",
            "--delegation",
            "inherit",
            "--model",
            "haiku",
            "--effort",
            "low",
        ])
        .env("CLAUDE_CODE_SUBAGENT_MODEL", "sonnet")
        .env("CLAUDE_CODE_EFFORT_LEVEL", "high")
        .output()
        .unwrap();
    assert_launch(&output);
    assert_eq!(
        fixture.arguments("delegation"),
        ["haiku", "1", "low"].map(OsString::from)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Inheritance requested (model and effort)")
    );

    let unresolved = fixture
        .command()
        .args(["run", "claude", "--delegation", "inherit"])
        .output()
        .unwrap();
    assert_eq!(unresolved.status.code(), Some(2));
}

#[test]
fn catalog_errors_prevent_launch_and_clean_up_discovery() {
    let fixture = Fixture::new();
    for (case, needle) in [
        ("empty", "no visible models"),
        ("repeated", "cursor"),
        ("fail", "closed"),
    ] {
        let output = fixture
            .command()
            .args(["run", "codex", "--prompt", "task"])
            .env("RDD_CASE", case)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(needle),
            "{output:?}"
        );
        assert!(!fixture.0.join("launched").exists());
        fixture.assert_catalog_reaped();
    }
}

#[test]
fn discovery_can_be_cancelled_and_times_out() {
    let fixture = Fixture::new();
    let mut process = fixture
        .command()
        .args(["run", "codex", "--prompt", "task"])
        .env("RDD_CASE", "hold")
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !fixture.0.join("pid").exists() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(fixture.0.join("pid").exists());
    assert_eq!(
        unsafe { libc::kill(process.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    assert_eq!(process.wait().unwrap().code(), Some(130));
    fixture.assert_catalog_reaped();

    let output = fixture
        .command()
        .args(["run", "codex", "--prompt", "task"])
        .env("RDD_CASE", "hold")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("timed out"));
    assert!(!fixture.0.join("launched").exists());
    fixture.assert_catalog_reaped();
}

#[test]
fn claude_receives_additive_guidance_and_preserves_os_arguments() {
    let fixture = Fixture::new();
    let path = OsString::from_vec(b"settings-\xff.json".to_vec());
    let output = fixture
        .command()
        .args([
            "run",
            "claude",
            "--model",
            "sonnet",
            "--effort",
            "high",
            "--headless",
            "--prompt",
            "Task text without changes",
            "--seed",
            "42",
            "--",
            "--settings",
        ])
        .arg(&path)
        .args([
            "--append-system-prompt",
            "User guidance",
            "--no-session-persistence",
        ])
        .output()
        .unwrap();
    assert_launch(&output);
    let args = fixture.arguments("launched");
    assert_eq!(args[1], "--print");
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--settings" && pair[1] == path)
    );
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--model" && pair[1] == "sonnet")
    );
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--effort" && pair[1] == "high")
    );
    let appended: Vec<_> = args
        .windows(2)
        .filter(|pair| pair[0] == "--append-system-prompt")
        .collect();
    assert_eq!(appended.len(), 1);
    assert!(
        appended[0][1]
            .to_str()
            .unwrap()
            .starts_with("User guidance\n\nRDD approach")
    );
    assert_eq!(args.last().unwrap(), "Task text without changes");

    let mut attached = OsString::from("--settings=");
    attached.push(&path);
    let output = fixture
        .command()
        .args(["run", "claude", "--"])
        .arg(attached)
        .output()
        .unwrap();
    assert_launch(&output);
    assert!(
        fixture
            .arguments("launched")
            .windows(2)
            .any(|pair| pair[0] == "--settings" && pair[1] == path)
    );
}

#[test]
fn mixed_pool_replays_and_opencode_uses_the_qualified_model_id() {
    let fixture = Fixture::new();
    let a = fixture.draw(&[
        "run",
        "codex,claude,opencode",
        "--prompt",
        "task",
        "--seed",
        "6",
    ]);
    let b = fixture.draw(&[
        "run",
        "opencode,codex,claude",
        "--prompt",
        "task",
        "--seed",
        "6",
    ]);
    assert_eq!(a, b);
    assert!(!fixture.0.join("launched").exists());
    let inherited = fixture.draw(&["run", "opencode", "--prompt", "task"]);
    assert_catalog_source(&inherited, "inherited");
    assert_eq!(inherited["agent"], "opencode");
    assert!(inherited["model"].is_null());

    let output = fixture
        .command()
        .args([
            "run",
            "opencode",
            "--prompt",
            "Task text",
            "--headless",
            "--model",
            "example/model-123",
            "--",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_launch(&output);
    let args = fixture.arguments("launched");
    assert_eq!(args[1], "run");
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--model" && pair[1] == "example/model-123")
    );
    assert!(
        args.last()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("Task text\n\nRDD approach")
    );
}

#[test]
fn conflicting_native_selection_is_rejected_before_discovery() {
    let fixture = Fixture::new();
    for opts in [
        &["--model", "alpha"][..],
        &["--config", "model=alpha"],
        &["-c", "model_reasoning_effort=\"low\""],
        &["--remote", "unix:///tmp/codex"],
    ] {
        let output = fixture
            .command()
            .args(["run", "codex", "--prompt", "task", "--"])
            .args(opts)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(!fixture.0.join("discovery").exists());
    }
    let output = fixture
        .command()
        .args([
            "run",
            "codex",
            "--headless",
            "--prompt",
            "task",
            "--",
            "-a",
            "on-request",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires interactive launch"));
    assert!(!fixture.0.join("discovery").exists());
}

#[test]
fn a_missing_nominee_or_unavailable_executable_stops_the_launch() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.0.join("claude")).unwrap();
    let output = fixture
        .command()
        .env("PATH", &fixture.0)
        .args(["run", "codex,claude", "--prompt", "task"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("claude executable not found"));
    assert!(!fixture.0.join("discovery").exists());

    let output = fixture
        .command()
        .env("RDD_CASE", "vanish")
        .args(["run", "codex", "--prompt", "task"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not start Codex"));
    assert!(!fixture.0.join("launched").exists());
}
