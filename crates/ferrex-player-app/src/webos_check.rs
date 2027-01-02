//! Entry point for the separate TV exercise. The normal IPK omits this module.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

static ACK: AtomicBool = AtomicBool::new(false);

extern "C" fn acknowledge(_: libc::c_int) {
    ACK.store(true, Ordering::Relaxed);
}

fn wait_for_host(seconds: u64) -> Result<()> {
    let since = Instant::now();
    while !ACK.swap(false, Ordering::Relaxed) {
        ensure!(since.elapsed().as_secs() < seconds, "TV driver timed out");
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn check_status(status: &str) -> Result<()> {
    for key in ["Uid:", "Gid:"] {
        let mut ids = status
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .context("Missing app identity")?
            .split_whitespace();
        let real = ids.next().context("Empty app identity")?;
        ensure!(
            real.parse::<u32>()? != 0 && ids.eq([real, real, real]),
            "Expected a normal app"
        );
    }
    for key in ["CapPrm:", "CapEff:"] {
        let caps = status
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .context("Missing capabilities")?
            .trim();
        ensure!(u64::from_str_radix(caps, 16)? == 0, "Elevated process");
    }
    Ok(())
}

fn sandbox() -> Result<()> {
    check_status(&fs::read_to_string("/proc/self/status")?)
}

fn create_private(dir: &Path) -> Result<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    Ok(())
}

fn exercise(
    profile: &Path,
    frames: &Path,
    start: fn() -> crate::Result,
) -> Result<()> {
    let exe = std::env::current_exe()?;
    let fixtures = exe.parent().context("App directory")?.join("fixtures");
    ensure!(fixtures.is_dir(), "Missing generated media");
    // SAFETY: entry runs before the runtime and before creating any threads.
    unsafe {
        std::env::set_var("HOME", profile);
        std::env::set_var("XDG_DATA_HOME", profile);
        std::env::set_var("FERREX_TV_QA", "device");
        std::env::set_var("FERREX_TV_QA_OUTPUT", frames);
        std::env::set_var("FERREX_TV_QA_STANDBY", "1");
        std::env::set_var("FERREX_SERVER_URL", "http://127.0.0.1:9");
        std::env::set_var("RUST_LOG", "error");
        std::env::remove_var("FERREX_TV_QA_RECONNECT");
    }
    // Prefer the new test profile even if another app has an existing
    // profile on the persistent volume. Never open that app's credentials.
    create_private(&profile.join(".ferrex-webos"))?;
    let actual = crate::initialize_webos()?;
    ensure!(
        actual == profile.canonicalize()?.join(".ferrex-webos"),
        "Wrong TV profile"
    );
    // A panic on a background task also invalidates this run.
    static PANICKED: AtomicBool = AtomicBool::new(false);
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICKED.store(true, Ordering::Relaxed);
        // Never include a panic payload, server address or path in device evidence.
        let line = info.location().map_or(0, |location| location.line());
        let _ = writeln!(io::stdout(), "FAULT panic_line={line}");
        default(info);
    }));
    start()
        .map_err(|error| anyhow::anyhow!("TV exercise failed: {error:?}"))?;
    ensure!(!PANICKED.load(Ordering::Relaxed), "TV worker panicked");
    Ok(())
}

fn run(start: fn() -> crate::Result) -> Result<()> {
    sandbox()?;
    let pid = std::process::id();
    let temp = Path::new("/tmp").join(format!("ferrex-tv-{pid}"));
    let frames = temp.join("frames");
    let profile =
        Path::new("/media/developer").join(format!(".ferrex-tv-check-{pid}"));
    create_private(&temp)?;
    let attempt = (|| -> Result<()> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temp.join("result.log"))?;
        // SAFETY: this single-threaded entry owns stdout and installs one
        // signal handler. The handler only sets a lock-free flag. The alarm
        // bounds the entire exercise even if the SSH connection goes away.
        unsafe {
            ensure!(
                libc::signal(
                    libc::SIGUSR1,
                    acknowledge as *const () as libc::sighandler_t
                ) != libc::SIG_ERR,
                "Handler failed"
            );
            libc::alarm(180);
            ensure!(
                libc::dup2(file.as_raw_fd(), libc::STDOUT_FILENO) >= 0,
                "Log failed"
            );
        }
        println!("READY pid={pid}");
        io::stdout().flush()?;
        // The host verifies the executable, chroot, UID and capabilities
        // independently before sending SIGUSR1.
        wait_for_host(15)?;
        sandbox()?;
        create_private(&frames)?;
        create_private(&profile)?;
        let now = Instant::now();
        let result =
            std::panic::catch_unwind(|| exercise(&profile, &frames, start))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Exercise panic")));
        let clean = fs::remove_dir_all(&profile);
        let rss = fs::read_to_string("/proc/self/status")?
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| {
                value.split_whitespace().next()?.parse::<usize>().ok()
            })
            .unwrap_or_default();
        ACK.store(false, Ordering::Relaxed);
        println!(
            "RESULT ok={} cleanup={} elapsed_ms={} rss_kib={rss}",
            u8::from(result.is_ok()),
            u8::from(clean.is_ok()),
            now.elapsed().as_millis()
        );
        io::stdout().flush()?;
        // PNGs live only in the app's tmpfs until the host reads them.
        wait_for_host(50)?;
        clean?;
        result
    })();
    fs::remove_dir_all(&temp)?;
    attempt
}

/// Dispatch only the test IPK's executable. Development builds on Linux
/// use the same TV shell without this hardware handshake.
pub fn launch(start: fn() -> crate::Result) -> crate::Result {
    if !std::env::current_exe().is_ok_and(|p| p.ends_with("ferrex-tv-check")) {
        return start();
    }
    match run(start) {
        Ok(()) => Ok(()),
        Err(error) => {
            eprintln!("TV check: {error}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_an_unprivileged_application() {
        let good = "Uid:\t100 100 100 100\nGid:\t31 31 31 31\nCapEff:\t0000\nCapPrm:\t0000\n";
        check_status(good).unwrap();
        for bad in [
            good.replace("100", "0"),
            good.replace("31 31", "31 30"),
            good.replace("CapEff:", "Missing:"),
            good.replace("CapPrm:\t0000", "CapPrm:\t0020"),
        ] {
            assert!(check_status(&bad).is_err());
        }
    }
}
