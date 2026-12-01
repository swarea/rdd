#![cfg(windows)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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
        "powershell.exe -NoProfile -Command \"",
        "[IO.File]::WriteAllText($env:RDD_TEST_PID_FILE, [string]$PID); ",
        "Start-Sleep -Seconds 30\"\r\n",
    );
    fs::write(fixture.0.join("codex.cmd"), script).unwrap();

    let path = env::join_paths(
        std::iter::once(fixture.0.clone()).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rdd"))
        .env("RDD_JOURNAL", "off")
        .current_dir(&fixture.0)
        .env("PATH", path)
        .env("RDD_TEST_PID_FILE", &pid_file)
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
