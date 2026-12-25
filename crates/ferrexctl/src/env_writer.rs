//! `.env` merge and write utilities used by the init tool.
//!
//! The writer enforces the managed/unmanaged ownership model and keeps the
//! final file layout aligned with `.env.example`, while preserving user
//! overrides and custom lines across runs.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::Path,
};

use anyhow::{Context, Result};
use tempfile::Builder;

/// Keys this run rewrites: every key in `managed_keys` plus every key that
/// init emitted in `managed`, such as the `--postgres-preset` values, which are
/// not managed by default so that a plain init keeps them.
fn owned_keys(
    managed: &[(String, String)],
    managed_keys: &HashSet<String>,
) -> HashSet<String> {
    managed_keys
        .iter()
        .cloned()
        .chain(managed.iter().map(|(key, _)| key.clone()))
        .collect()
}

/// Render one `KEY=value` line that dotenv readers parse back to `value`.
///
/// Plain values are written bare. A value with whitespace, a quote, `\`, `$`
/// or `#` is single-quoted, which dotenv readers take literally, unless it
/// holds `'`, `\` or a newline: dotenv readers treat `\'` inside single quotes
/// as an escaped quote, so those values are double-quoted with `\`, `"`, `$`
/// and newlines backslash-escaped. A value already wrapped in matching quotes,
/// such as the `POSTGRES_INITDB_ARGS` default, is written as is.
fn render_env_line(key: &str, value: &str) -> String {
    let bytes = value.as_bytes();
    let pre_quoted = bytes.len() >= 2
        && [b'"', b'\''].iter().any(|&quote| {
            bytes[0] == quote
                && bytes[bytes.len() - 1] == quote
                && !bytes[1..bytes.len() - 1].contains(&quote)
        });
    let needs_quotes = !pre_quoted
        && value.chars().any(|c| {
            c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '$' | '#')
        });
    if !needs_quotes {
        return format!("{key}={value}");
    }
    if !value.contains(['\'', '\\', '\n']) {
        return format!("{key}='{value}'");
    }
    let mut escaped = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '$' => escaped.push_str("\\$"),
            '\n' => escaped.push_str("\\n"),
            _ => escaped.push(c),
        }
    }
    format!("{key}=\"{escaped}\"")
}

/// Merge managed key/value pairs into an existing `.env` content, preserving
/// unknown/user-managed lines verbatim and appending managed entries in a
/// stable order. Keys emitted in `managed` replace their existing lines even
/// when they are not in `managed_keys`.
pub fn merge_env_contents(
    existing: &str,
    managed: &[(String, String)],
    managed_keys: &HashSet<String>,
) -> String {
    let owned = owned_keys(managed, managed_keys);
    let mut merged: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            merged.push(line.to_string());
            continue;
        }
        if trimmed.starts_with('#') {
            merged.push(line.to_string());
            continue;
        }

        let key = line.split_once('=').map(|(k, _)| k.trim()).unwrap_or(" ");

        if owned.contains(key) {
            // Skip managed keys so we can re-append them with fresh values.
            continue;
        }

        merged.push(line.to_string());
    }

    for (key, value) in managed {
        merged.push(render_env_line(key, value));
    }

    // Ensure file terminates with a newline for POSIX friendliness.
    let mut output = merged.join("\n");
    if !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

/// Merge managed key/value pairs using `.env.example` as a layout template
/// when available.
///
/// Behavior:
/// - Section banners and comments from the template are preserved as-is.
/// - Managed keys present in the template are rendered using `managed` values.
/// - For non-managed keys present in the template, user overrides in
///   `existing` take precedence, otherwise the template value is used.
/// - Keys emitted in `managed` are treated as managed for this run even when
///   they are not in `managed_keys`; those missing from the template are
///   appended after it.
/// - Keys and comments that do not appear in the template are appended verbatim
///   in a `Custom overrides` section at the end.
pub fn merge_env_with_template(
    existing: &str,
    managed: &[(String, String)],
    managed_keys: &HashSet<String>,
    template: &str,
) -> String {
    let owned = owned_keys(managed, managed_keys);

    // Build a map of managed key/value pairs for quick lookup.
    let mut managed_map: HashMap<String, String> = HashMap::new();
    for (key, value) in managed {
        managed_map.insert(key.clone(), value.clone());
    }

    // First pass over template: collect known keys and standard comments.
    let mut template_keys: HashSet<String> = HashSet::new();
    let mut template_comments: HashSet<String> = HashSet::new();

    for line in template.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            template_comments.insert(line.to_string());
            continue;
        }
        if let Some((raw_key, _)) = line.split_once('=') {
            let key = raw_key.trim();
            if !key.is_empty() {
                template_keys.insert(key.to_string());
            }
        }
    }

    // Second pass over existing: capture user overrides for known keys and
    // collect custom keys/comments that do not exist in the template.
    let mut user_overrides: HashMap<String, String> = HashMap::new();
    let mut custom_lines: Vec<String> = Vec::new();
    let mut seen_custom = false;

    for line in existing.lines() {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            if seen_custom {
                custom_lines.push(line.to_string());
            }
            continue;
        }

        if trimmed.starts_with('#') {
            // Skip comments that come from the template or from prior
            // ferrexctl runs; keep others as custom.
            if template_comments.contains(line)
                || trimmed
                    == "# Custom overrides (preserved from previous runs)"
                || trimmed
                    == "# Managed keys generated by ferrexctl (not present in template)"
            {
                continue;
            }
            custom_lines.push(line.to_string());
            seen_custom = true;
            continue;
        }

        let key = line.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
        if key.is_empty() {
            // Treat malformed lines as custom.
            custom_lines.push(line.to_string());
            seen_custom = true;
            continue;
        }

        if owned.contains(key) {
            // Old managed values are discarded in favor of the fresh set.
            continue;
        }

        if template_keys.contains(key) {
            // User override for a known (non-managed) template key.
            user_overrides.insert(key.to_string(), line.to_string());
        } else {
            // Fully custom key; preserve in the custom section.
            custom_lines.push(line.to_string());
            seen_custom = true;
        }
    }

    // Third pass: render the final output using the template as the layout.
    let mut output: Vec<String> = Vec::new();
    let mut used_managed: HashSet<String> = HashSet::new();

    for line in template.lines() {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            output.push(line.to_string());
            continue;
        }

        if trimmed.starts_with('#') {
            output.push(line.to_string());
            continue;
        }

        let (raw_key, _rest) = match line.split_once('=') {
            Some(pair) => pair,
            None => {
                // Not a standard KEY=VALUE line; preserve as-is.
                output.push(line.to_string());
                continue;
            }
        };

        let key = raw_key.trim();
        if key.is_empty() {
            output.push(line.to_string());
            continue;
        }

        if owned.contains(key) {
            if let Some(value) = managed_map.get(key) {
                output.push(render_env_line(key, value));
                used_managed.insert(key.to_string());
            } else {
                // Managed key in template without a computed value; keep the
                // template's line to avoid dropping it silently.
                output.push(line.to_string());
            }
        } else if let Some(override_line) = user_overrides.get(key) {
            // Known but user-managed key; honor the user's line.
            output.push(override_line.clone());
        } else {
            // Template default for a non-managed key.
            output.push(line.to_string());
        }
    }

    // Append any managed keys that are not present in the template.
    let mut extra_managed: Vec<String> = Vec::new();
    for (key, value) in managed {
        if owned.contains(key) && !used_managed.contains(key) {
            extra_managed.push(render_env_line(key, value));
        }
    }

    if !extra_managed.is_empty() {
        if !output.is_empty()
            && !output.last().map(|l| l.trim().is_empty()).unwrap_or(true)
        {
            output.push(String::new());
        }
        output.push(
            "# Managed keys generated by ferrexctl (not present in template)"
                .to_string(),
        );
        output.extend(extra_managed);
    }

    // Append custom overrides section if needed.
    if !custom_lines.is_empty() {
        if !output.is_empty()
            && !output.last().map(|l| l.trim().is_empty()).unwrap_or(true)
        {
            output.push(String::new());
        }
        output.push(
            "# Custom overrides (preserved from previous runs)".to_string(),
        );
        output.extend(custom_lines);
    }

    let mut result = output.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Atomically write content to `path`, preserving the original permissions when
/// the file already exists.
pub fn write_env_atomically(path: &Path, contents: &str) -> Result<()> {
    let dir = path
        .parent()
        .map(|p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        })
        .unwrap_or_else(|| Path::new("."));

    // The temp file is created in the target directory, so it must exist first.
    fs::create_dir_all(dir).with_context(|| {
        format!("failed to create parent directory {}", dir.display())
    })?;

    let mut builder = Builder::new();
    builder.prefix(".env.tmp");
    let mut tmp = builder
        .tempfile_in(dir)
        .context("failed to create temp file for env write")?;

    tmp.as_file_mut()
        .write_all(contents.as_bytes())
        .context("failed to write env contents")?;

    // Preserve permissions when possible (POSIX only for now).
    if let Ok(metadata) = fs::metadata(path) {
        #[cfg(unix)]
        {
            let perms = metadata.permissions();
            tmp.as_file_mut()
                .set_permissions(perms)
                .context("failed to preserve .env permissions")?;
        }
    }

    tmp.persist(path)
        .context("failed to atomically persist env file")?;

    Ok(())
}

/// Load a `.env`-style file into a `HashMap`, treating a missing file as empty.
pub fn read_env_map(path: &Path) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    if !path.exists() {
        return Ok(map);
    }
    for entry in dotenvy::from_path_iter(path)? {
        let (k, v) = entry?;
        map.insert(k, v);
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_env_atomically_creates_missing_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("deploy/prod/.env");
        write_env_atomically(&path, "A=1\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "A=1\n");
    }

    #[test]
    fn template_merge_writes_emitted_keys_the_template_only_comments() {
        let template = "\
SERVER_HOST=localhost
# FERREX_POSTGRES_PRESET=medium
# FERREX_POSTGRES_SHARED_BUFFERS=4GB
# FERREX_POSTGRES_WORK_MEM=64MB
";
        let managed_keys: HashSet<String> =
            ["SERVER_HOST".to_string()].into_iter().collect();
        let kv = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let live = |merged: &str, line: &str| {
            merged.lines().filter(|l| *l == line).count()
        };

        // First `init --postgres-preset medium`: the user already set
        // WORK_MEM, so init emits the other preset values only.
        let existing = "FERREX_POSTGRES_WORK_MEM=128MB\n";
        let first_run = kv(&[
            ("SERVER_HOST", "0.0.0.0"),
            ("FERREX_POSTGRES_SHARED_BUFFERS", "4GB"),
            ("FERREX_POSTGRES_PRESET", "medium"),
        ]);
        let first = merge_env_with_template(
            existing,
            &first_run,
            &managed_keys,
            template,
        );
        assert_eq!(live(&first, "SERVER_HOST=0.0.0.0"), 1);
        assert_eq!(live(&first, "FERREX_POSTGRES_SHARED_BUFFERS=4GB"), 1);
        assert_eq!(live(&first, "FERREX_POSTGRES_PRESET=medium"), 1);
        assert_eq!(live(&first, "FERREX_POSTGRES_WORK_MEM=128MB"), 1);

        // Re-running init finds the preset values in `.env` and emits only
        // the preset name, which must replace the old line, not repeat it.
        let second_run = kv(&[
            ("SERVER_HOST", "0.0.0.0"),
            ("FERREX_POSTGRES_PRESET", "medium"),
        ]);
        let second = merge_env_with_template(
            &first,
            &second_run,
            &managed_keys,
            template,
        );
        assert_eq!(live(&second, "FERREX_POSTGRES_SHARED_BUFFERS=4GB"), 1);
        assert_eq!(live(&second, "FERREX_POSTGRES_PRESET=medium"), 1);
        assert_eq!(live(&second, "FERREX_POSTGRES_WORK_MEM=128MB"), 1);
    }

    #[test]
    fn written_values_read_back_unchanged() {
        let initdb = "--auth-host=scram-sha-256 --auth-local=scram-sha-256";
        let tricky = [
            ("MEDIA_ROOT", "/srv/My Media"),
            ("FERREX_DEMO_OPTIONS", r#"{"movies": {"count": 5}}"#),
            ("SCANNER_CONFIG_JSON", r#"{"name":"it's"}"#),
            ("TLS_CIPHER_SUITES", r"C:\Media\"),
            ("FERREX_DEMO_PASSWORD", "pa$word"),
            ("FERREX_DEMO_USERNAME", "it's $HOME #1"),
        ];
        // A plain key follows each tricky one, so a value that swallows the
        // next line drops that key from the map read back.
        let mut managed: Vec<(String, String)> = Vec::new();
        for (i, (key, value)) in tricky.iter().enumerate() {
            managed.push((key.to_string(), value.to_string()));
            managed.push((format!("PLAIN_{i}"), format!("plain{i}")));
        }
        managed.push(("POSTGRES_INITDB_ARGS".into(), format!("\"{initdb}\"")));
        managed.push(("DATABASE_HOST".into(), "newhost".into()));
        let managed_keys: HashSet<String> =
            managed.iter().map(|(key, _)| key.clone()).collect();
        let mut expected: HashMap<String, String> =
            managed.iter().cloned().collect();
        expected.insert("POSTGRES_INITDB_ARGS".into(), initdb.into());

        // Some tricky keys are in the template, the rest are appended.
        let template = "\
MEDIA_ROOT=/change/me
PLAIN_0=
TLS_CIPHER_SUITES=
PLAIN_3=
POSTGRES_INITDB_ARGS=
";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        let merges: [&dyn Fn(&str) -> String; 2] = [
            &|existing| merge_env_contents(existing, &managed, &managed_keys),
            &|existing| {
                merge_env_with_template(
                    existing,
                    &managed,
                    &managed_keys,
                    template,
                )
            },
        ];
        for merge in merges {
            let merged = merge("");
            assert!(merged.lines().any(|l| l == "DATABASE_HOST=newhost"));
            assert!(
                merged
                    .lines()
                    .any(|l| l == format!("POSTGRES_INITDB_ARGS=\"{initdb}\""))
            );
            write_env_atomically(&path, &merged).unwrap();
            assert_eq!(read_env_map(&path).unwrap(), expected, "{merged}");
            assert_eq!(merge(&merged), merged);
        }
    }
}
