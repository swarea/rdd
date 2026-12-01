use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn setup(directory: &Path, action: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rdd"))
        .env("RDD_JOURNAL", "off")
        .args(["integrate", "pi", action, "--agent-dir"])
        .arg(directory)
        .output()
        .unwrap()
}

fn draw(profile: &Path, elapsed: Option<u32>) -> Output {
    draw_holding(profile, elapsed, Value::Null)
}

fn draw_holding(profile: &Path, elapsed: Option<u32>, retained: Value) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdd"))
        .env("RDD_JOURNAL", "off")
        .arg("__pi-draw")
        .arg(profile)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An invalid profile ends the sampler before it reads the catalog.
    let _ = writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "current": { "model": "alpha", "provider": "local", "efforts": ["off"] },
            "models": [
                { "model": "alpha", "provider": "local", "efforts": ["off"] },
                { "model": "local/beta", "provider": "other", "efforts": ["low", "high"] }
            ],
            "elapsed_seconds": elapsed,
            "retained": retained,
        })
    );
    child.wait_with_output().unwrap()
}

#[test]
fn integration_manages_only_its_extension_file() {
    let scratch = tempfile::tempdir().unwrap();
    let directory = scratch.path().join("custom pi directory");
    let extensions = directory.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    fs::write(directory.join("settings.json"), "user settings").unwrap();
    fs::write(directory.join("rdd.json"), "user profile").unwrap();
    fs::write(extensions.join("unrelated.ts"), "other extension").unwrap();

    let result = setup(&directory, "status");
    assert!(String::from_utf8_lossy(&result.stdout).contains("not installed"));
    let installed = extensions.join("rdd.ts");
    for _ in 0..2 {
        let result = setup(&directory, "enable");
        assert!(result.status.success(), "{result:?}");
        let source = fs::read_to_string(&installed).unwrap();
        assert!(source.starts_with("// Managed by rdd integrate pi\n"));
        assert!(source.contains("custom pi directory"));
        assert!(!source.contains("const installation = { program: \"\", profile: \"\" };"));
        assert_eq!(fs::read_dir(&extensions).unwrap().count(), 2);
    }
    assert!(setup(&directory, "disable").status.success());
    assert!(setup(&directory, "disable").status.success());
    assert!(!installed.exists());
    assert_eq!(
        fs::read(directory.join("settings.json")).unwrap(),
        b"user settings"
    );
    assert_eq!(
        fs::read(directory.join("rdd.json")).unwrap(),
        b"user profile"
    );
    assert_eq!(
        fs::read(extensions.join("unrelated.ts")).unwrap(),
        b"other extension"
    );

    fs::write(&installed, "user extension at the reserved path").unwrap();
    for action in ["enable", "disable"] {
        assert_eq!(setup(&directory, action).status.code(), Some(2));
        assert_eq!(
            fs::read(&installed).unwrap(),
            b"user extension at the reserved path"
        );
    }
}

#[test]
fn native_catalog_controls_model_and_effort_and_rejects_unavailable_candidates() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let original = draw(&profile, None);
    let original: Value = serde_json::from_slice(&original.stdout).unwrap();
    assert_eq!(original["provider"], "local");
    assert_eq!(original["model"], "alpha");
    assert_eq!(original["effort"], "off");
    assert_eq!(original["applied"], false);

    fs::write(
        &profile,
        r#"{"models":[{"provider":"other","model":"local/beta","efforts":["high"]}],
            "min_interval_seconds":10}"#,
    )
    .unwrap();
    let beta = json!({"provider": "other", "model": "local/beta", "effort": "high"});
    let held = draw_holding(&profile, Some(9), beta.clone());
    assert!(held.status.success(), "{held:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&held.stdout).unwrap(),
        Value::Null
    );
    // Within the interval, only a draw that the profile still authorizes is held.
    let alpha = json!({"provider": "local", "model": "alpha", "effort": "off"});
    for retained in [
        Value::Null,
        alpha,
        json!({"provider": "other", "model": "local/beta", "effort": "low"}),
    ] {
        let fresh = draw_holding(&profile, Some(9), retained);
        let fresh: Value = serde_json::from_slice(&fresh.stdout).unwrap();
        assert_eq!(
            (&fresh["model"], &fresh["effort"]),
            (&json!("local/beta"), &json!("high"))
        );
    }
    let elapsed = draw(&profile, Some(10));
    let elapsed: Value = serde_json::from_slice(&elapsed.stdout).unwrap();
    assert_eq!(elapsed["provider"], "other");
    assert_eq!(elapsed["model"], "local/beta");
    assert_eq!(elapsed["effort"], "high");

    fs::write(&profile, "{ not json").unwrap();
    assert_eq!(draw_holding(&profile, Some(1), beta).status.code(), Some(2));
    for model in [
        r#"{"provider":"other","model":"missing"}"#,
        r#"{"provider":"other","model":"local/beta","efforts":["medium"]}"#,
        r#"{"provider":"other","model":"local/beta","efforts":[]}"#,
    ] {
        fs::write(&profile, format!(r#"{{"models":[{model}]}}"#)).unwrap();
        let output = draw(&profile, None);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
    }
}
