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
}
