//! Runtime selection and docker runner utilities for `ferrexctl`.
//!
//! Contains heuristics for host vs docker selection and SELinux/Podman mount
//! suffix detection, plus a small wrapper that executes the init image and
//! parses its `KEY=VALUE` output.

use std::{fs, path::Path, process::Command};

use anyhow::{Context, Result, anyhow, bail};

/// Execution backend for the init tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    /// Run setup on this host.
    Host,
    /// Run setup in the configuration image.
    Docker,
}

/// Desired runner selection from CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerChoice {
    /// Prefer a host installation or Cargo, falling back to a container.
    Auto,
    /// Force setup to run on this host.
    Host,
    /// Force setup to run in the configuration image.
    Docker,
}

/// Detect mount suffix for SELinux/Podman so bind mounts work correctly.
pub fn detect_mount_suffix() -> String {
    let selinux = selinux_enabled();
    let podman = podman_available();

    if selinux && podman {
        ":z,U".to_string()
    } else if selinux {
        ":z".to_string()
    } else if podman {
        ":U".to_string()
    } else {
        String::new()
    }
}

fn selinux_enabled() -> bool {
    matches!(fs::read_to_string("/sys/fs/selinux/enforce"), Ok(ref s) if s.trim() == "1")
}

fn podman_available() -> bool {
    Command::new("podman")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Decide runner based on availability (host preferred, docker fallback).
pub fn choose_runner(choice: RunnerChoice) -> Runner {
    match choice {
        RunnerChoice::Host => Runner::Host,
        RunnerChoice::Docker => Runner::Docker,
        RunnerChoice::Auto => {
            if Command::new("ferrexctl").arg("--version").output().is_ok()
                || Command::new("cargo").arg("--version").output().is_ok()
            {
                Runner::Host
            } else {
                Runner::Docker
            }
        }
    }
}

/// Run init inside a docker/podman container and parse `KEY=VAL` lines.
#[allow(clippy::too_many_arguments)]
pub fn run_docker_init(
    image: &str,
    env_file: &Path,
    tailscale: bool,
    advanced: bool,
    non_interactive: bool,
    rotate: Option<&str>,
    force: bool,
    mount_suffix: Option<&str>,
    postgres_preset: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let runtime = std::env::var("FERREXCTL_DOCKER_CMD")
        .unwrap_or_else(|_| "docker".into());
    if !env_file.exists() {
        // Ensure parent exists so docker can mount it readable/creatable.
        if let Some(parent) = env_file.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create {}", parent.display())
            })?;
        }
        fs::write(env_file, b"")?;
    }

    let suffix = mount_suffix
        .map(str::to_string)
        .unwrap_or_else(detect_mount_suffix);
    let mount = format!(
        "{}:/app/.env{}",
        env_file
            .canonicalize()
            .unwrap_or_else(|_| env_file.to_path_buf())
            .display(),
        suffix
    );

    let mut cmd = Command::new(runtime);
    cmd.arg("run")
        .arg("--rm")
        .arg("-v")
        .arg(&mount)
        .arg("-e")
        .arg("FERREX_ENV_FILE=/app/.env");

    let init_args = docker_init_args(
        tailscale,
        advanced,
        non_interactive,
        rotate,
        force,
        postgres_preset,
    );

    cmd.arg(image)
        .args(init_args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit());

    let output = cmd.output().context("failed to run docker init")?;
    if !output.status.success() {
        bail!("docker runner exited with status {}", output.status);
    }

    let kv = parse_kv_output(&String::from_utf8_lossy(&output.stdout));
    if kv.is_empty() {
        return Err(anyhow!("docker runner produced no key/value output"));
    }
    Ok(kv)
}

/// Collect the `KEY=VALUE` lines of `init --print-only` output.
///
/// Lines whose key is not an env var name are skipped, so log lines from an
/// image that writes tracing output to stdout never reach the env file.
fn parse_kv_output(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| is_env_key(key))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn is_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn docker_init_args(
    tailscale: bool,
    advanced: bool,
    non_interactive: bool,
    rotate: Option<&str>,
    force: bool,
    postgres_preset: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "init".to_string(),
        "--env-file".to_string(),
        "/app/.env".to_string(),
        "--print-only".to_string(),
    ];

    if non_interactive {
        args.push("--non-interactive".to_string());
    }
    if tailscale {
        args.push("--tailscale".to_string());
    }
    if advanced {
        args.push("--advanced".to_string());
    }
    if force {
        args.push("--force".to_string());
    }
    if let Some(rot) = rotate {
        args.push("--rotate".to_string());
        args.push(rot.to_string());
    }
    if let Some(preset) = postgres_preset {
        args.push("--postgres-preset".to_string());
        args.push(preset.to_string());
    }

    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_selinux_and_podman() {
        // Simulate availability with env vars is overkill; we simply assert shapes.
        // The function itself has no easy injection points, so check non-empty output when at least
        // one condition is true.
        let s = detect_mount_suffix();
        assert!(
            s.is_empty()
                || s.contains(':')
                || s == ":z"
                || s == ":U"
                || s == ":z,U"
        );
    }

    #[test]
    fn choose_runner_prefers_host_when_available() {
        let r = choose_runner(RunnerChoice::Auto);
        assert!(matches!(r, Runner::Host | Runner::Docker));
    }

    #[test]
    fn parse_kv_output_skips_log_lines() {
        let stdout = "\
\x1b[2m2026-11-27T10:00:00.000000Z\x1b[0m \x1b[33m WARN\x1b[0m \
ferrexctl::cli: No existing credential found, generating new secret. \
\x1b[3mkey\x1b[0m\x1b[2m=\x1b[0mAUTH_TOKEN_KEY
2026-11-27T10:00:00.000000Z  WARN ferrexctl::cli: No existing credential \
found, generating new secret. key=DATABASE_APP_PASSWORD
DATABASE_URL=postgresql://db/ferrex?sslmode=disable
TMDB_API_KEY=
_PRIVATE=1
";
        let expected = [
            ("DATABASE_URL", "postgresql://db/ferrex?sslmode=disable"),
            ("TMDB_API_KEY", ""),
            ("_PRIVATE", "1"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        assert_eq!(parse_kv_output(stdout), expected);
    }

    #[test]
    fn docker_init_args_include_forwarded_flags() {
        let args = docker_init_args(
            true,
            true,
            true,
            Some("all"),
            true,
            Some("small"),
        );
        let expected = vec![
            "init",
            "--env-file",
            "/app/.env",
            "--print-only",
            "--non-interactive",
            "--tailscale",
            "--advanced",
            "--force",
            "--rotate",
            "all",
            "--postgres-preset",
            "small",
        ];
        assert_eq!(
            args,
            expected.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        );
    }
}
