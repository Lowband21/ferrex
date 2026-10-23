//! Real process ownership, graceful release and crash release; no renderer mocks.
use ferrex_player_auth::DeviceIdentity;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
};

fn child(root: &Path, hold: bool) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "profile_lock_child", "--nocapture"])
        .env("XDG_CONFIG_HOME", root)
        .env(
            "FERREX_PROFILE_LOCK_TEST_HOLD",
            if hold { "1" } else { "0" },
        )
        .env_remove("FERREX_PLAYER_DEMO_MODE")
        .env_remove("FERREX_DEMO_MODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn owner(root: &Path) -> Child {
    let mut child = child(root, true);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        assert_ne!(stdout.read_line(&mut line).unwrap(), 0);
        if line.contains("PROFILE_LOCKED") {
            break;
        }
        line.clear();
    }
    child.stdout = Some(stdout.into_inner());
    child
}
#[test]
#[ignore = "subprocess entry point, invoked by ownership regression"]
fn profile_lock_child() {
    let _owner = match DeviceIdentity::claim_profile() {
        Ok(owner) => owner,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(73);
        }
    };
    println!("PROFILE_LOCKED");
    std::io::stdout().flush().unwrap();
    if std::env::var("FERREX_PROFILE_LOCK_TEST_HOLD").unwrap() == "1" {
        std::io::stdin().read_exact(&mut [0u8]).unwrap();
    }
}
#[test]
fn same_profile_refuses_second_process_and_releases_on_exit_and_crash() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut first = owner(root.path());
    let second = child(root.path(), false).wait_with_output().unwrap();
    assert_eq!(second.status.code(), Some(73));
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("already running")
    );
    assert!(child(other.path(), false).wait().unwrap().success());
    first.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(first.wait().unwrap().success());
    assert!(child(root.path(), false).wait().unwrap().success());
    let mut crashed = owner(root.path());
    crashed.kill().unwrap();
    crashed.wait().unwrap();
    assert!(child(root.path(), false).wait().unwrap().success());
    // Persistent lock-file presence is never treated as a live owner.
    assert!(
        root.path()
            .join("ferrex-player/player-instance.lock")
            .exists()
    );
}
