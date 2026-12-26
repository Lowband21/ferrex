//! Help output for the public `ferrexctl` commands.

use assert_cmd::cargo::cargo_bin_cmd;

#[test]
fn stack_help_mentions_options() {
    let mut cmd = cargo_bin_cmd!("ferrexctl");
    let output = cmd
        .arg("stack")
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("stack up"), "stack help missing 'stack up'");
    // Detailed flags live on subcommand help; check stack up.
    let mut cmd_up = cargo_bin_cmd!("ferrexctl");
    let up_output = cmd_up
        .arg("stack")
        .arg("up")
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let up_text = String::from_utf8_lossy(&up_output);
    assert!(
        up_text.contains("--server"),
        "stack up help missing --server arg"
    );
    assert!(
        up_text.contains("--profile"),
        "stack up help missing --profile"
    );
}

#[test]
fn logs_command_is_documented() {
    let mut cmd = cargo_bin_cmd!("ferrexctl");
    let out = cmd
        .arg("logs")
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("--service"), "logs help missing service flag");
}

#[test]
fn db_subcommands_present() {
    let mut cmd = cargo_bin_cmd!("ferrexctl");
    let out = cmd
        .arg("db")
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("preflight"), "db help missing preflight");
    assert!(text.contains("migrate"), "db help missing migrate");
}

#[test]
fn init_print_only_keeps_logs_off_stdout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut cmd = cargo_bin_cmd!("ferrexctl");
    cmd.current_dir(dir.path())
        .arg("init")
        .arg("--env-file")
        .arg(dir.path().join(".env"))
        .arg("--non-interactive")
        .arg("--print-only")
        .arg("--runner")
        .arg("host")
        .env("FERREXCTL_TEST_SEED", "1");
    // A fresh init only logs its "generating new secret" warnings when no
    // secret source exists and the default `info` filter applies.
    for key in [
        "RUST_LOG",
        "DATABASE_APP_PASSWORD_FILE",
        "DATABASE_ADMIN_PASSWORD_FILE",
        "FERREX_APP_PASSWORD_FILE",
        "DATABASE_PASSWORD_FILE",
        "AUTH_PASSWORD_PEPPER_FILE",
        "AUTH_TOKEN_KEY_FILE",
        "FERREX_SETUP_TOKEN_FILE",
        "FERREX_INTERNAL_DB_RESET",
    ] {
        cmd.env_remove(key);
    }
    let output = cmd.assert().success().get_output().clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        stdout.contains("AUTH_TOKEN_KEY="),
        "missing init output on stdout: {stdout}"
    );
    let kv_line = regex::Regex::new(r"^[A-Z][A-Z0-9_]*=").unwrap();
    for line in stdout.lines() {
        assert!(
            kv_line.is_match(line),
            "non key/value line on stdout: {line:?}"
        );
    }
    assert!(
        stderr.contains("No existing credential found"),
        "expected init warnings on stderr: {stderr}"
    );
}
