#![cfg(windows)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn discovery_fixture_child() {
    if env::var_os("RDD_TEST_DISCOVERY_CHILD").is_some() {
        let pid_file = env::var_os("RDD_TEST_PID_FILE").unwrap();
        fs::write(pid_file, std::process::id().to_string()).unwrap();
        thread::sleep(Duration::from_secs(30));
    }
}

#[test]
fn catalog_timeout_terminates_the_app_server_behind_a_cmd_wrapper() {
    let path = env::temp_dir().join(format!("rdd-windows-discovery-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let fixture = Fixture(path);
    let pid_file = fixture.0.join("pid");
    let script = concat!(
        "@echo off\r\n",
        "set RDD_TEST_DISCOVERY_CHILD=1\r\n",
        "\"%RDD_TEST_DISCOVERY_EXE%\" --exact discovery_fixture_child --quiet >nul\r\n",
    );
    fs::write(fixture.0.join("codex.cmd"), script).unwrap();

    // Restrict discovery to the fixture. The wrapper starts its child by
    // absolute path, so a runner's own PATH cannot select a different Codex.
    let path = env::join_paths(std::iter::once(&fixture.0)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rdd"))
        .env("RDD_JOURNAL", "off")
        .current_dir(&fixture.0)
        .env("PATH", path)
        .env("RDD_TEST_PID_FILE", &pid_file)
        .env("RDD_TEST_DISCOVERY_EXE", env::current_exe().unwrap())
        .args(["run", "codex", "--dry-run", "--prompt", "test"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("timed out"),
        "{output:?}"
    );

    let pid: u32 = fs::read_to_string(pid_file).unwrap().parse().unwrap();
    let status = Command::new("powershell.exe")
        .env("RDD_TEST_CHILD_PID", pid.to_string())
        .args([
            "-NoProfile",
            "-Command",
            "if (Get-Process -Id $env:RDD_TEST_CHILD_PID -ErrorAction SilentlyContinue) { exit 1 }",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "discovery grandchild {pid} survived");
}
