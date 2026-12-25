//! Writes the reference page from the definitions.

use crate::{
    Applies, Fallback, Item, Kind, Level, Place, Setting, catalog, environment,
    write_size, write_time,
};
use std::{fmt::Write, time::Duration};

const HEAD: &str = "\
---
title: \"Settings\"
description: \"Every setting of a Ferrex server, with its limits, default and environment variable.\"
sidebar:
  order: 3
---

{/* Written by the tests of crates/ferrex-settings. Change the definitions there. */}

Change settings in the console, or in `ferrex.toml` in the server's own folder. Ferrex notices an edited file within seconds. The folder is `/config` in a container and `/var/lib/ferrex` on NixOS. `FERREX_CONFIG_DIR` names another one.

A value from the console or the file goes before one that the system declares, and that goes before the default.

- **Containers.** Every setting has an environment variable. It locks the setting, so that the console shows it but cannot change it. For a secret, the variable with `_FILE` after its name reads it from a file.
- **NixOS.** `services.ferrex.settings` takes the same names. The console can change them unless `services.ferrex.locked` names them.
- **Command line.** `ferrexctl settings list`, `get`, `set` and `unset` work on the same files.

```toml
[scanning.watch]
mode = \"timer\"
every = \"2m\"
```
";

/// The whole page.
pub fn page() -> String {
    let mut page = HEAD.to_owned();
    for section in catalog::SECTIONS {
        let _ = write!(page, "\n## {}\n\n{}\n", section.title, section.help);
        for level in [Level::Everyday, Level::Advanced] {
            let settings = section.settings.iter();
            for setting in settings.filter(|one| one.level == level) {
                entry(&mut page, setting);
            }
        }
    }
    page
}

fn entry(page: &mut String, setting: &Setting) {
    let _ = write!(
        page,
        "\n### `{}`\n\n**{}.** {}\n\n",
        setting.key,
        setting.title,
        plain(setting.help)
    );
    let mut facts = vec![shape(&setting.kind)];
    match setting.fallback {
        Fallback::Machine { says, .. } => {
            facts.push(format!("Default: {says}."));
        }
        _ => {
            let value = setting.fallback().to_string();
            if !value.is_empty() {
                facts.push(format!("Default: `{value}`."));
            }
        }
    }
    if setting.applies == Applies::Restart {
        facts.push("Counts after a restart.".into());
    }
    if setting.place == Place::Machine {
        facts.push("Cannot be changed in the console.".into());
    }
    let mut names = vec![format!("`{}`", environment::name(setting))];
    names.extend(setting.older.iter().map(|one| format!("`{}`", one.name())));
    facts.push(format!("Variable: {}.", names.join(" or ")));
    let _ = writeln!(page, "{}", facts.join(" "));
}

/// MDX would take these for its own syntax.
fn plain(text: &str) -> String {
    text.replace('{', "\\{").replace('<', "\\<")
}

fn shape(kind: &Kind) -> String {
    let time = |ms: u64| write_time(Duration::from_millis(ms));
    match *kind {
        Kind::Switch => "On or off.".into(),
        Kind::Number {
            min,
            max,
            unit,
            automatic,
        } => {
            let unit = if unit.is_empty() {
                ""
            } else {
                &format!(" {unit}")
            };
            let or = if automatic { ", or `automatic`" } else { "" };
            format!("A number from {min} to {max}{unit}{or}.")
        }
        Kind::Decimal { min, max } => format!("A number from {min} to {max}."),
        Kind::Time { min, max } => {
            format!("A time from `{}` to `{}`.", time(min), time(max))
        }
        Kind::Size { min, max } => {
            format!(
                "A size from `{}` to `{}`.",
                write_size(min),
                write_size(max)
            )
        }
        Kind::Choice { of } => {
            let all: Vec<_> =
                of.iter().map(|one| format!("`{}`", one.value)).collect();
            format!("One of {}.", all.join(", "))
        }
        Kind::Text { .. } => "A text.".into(),
        Kind::List {
            of: Item::Extension,
        } => "A list of file endings.".into(),
        Kind::List { of: Item::Text } => "A list.".into(),
        Kind::Path { folder: true, .. } => "The full path of a folder.".into(),
        Kind::Path { .. } => "The full path of a file.".into(),
        Kind::Socket => "An address with a port.".into(),
        Kind::Url { https: true } => "An address with `https://`.".into(),
        Kind::Url { .. } => "A web address.".into(),
        Kind::Secret { .. } => "A secret.".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, path::Path};

    #[test]
    fn the_reference_page_is_up_to_date() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/src/content/docs/operator/settings.mdx");
        let page = super::page();
        if env::var_os("FERREX_WRITE_REFERENCE").is_some() {
            fs::write(&path, &page).unwrap();
        }
        let written = fs::read_to_string(&path).unwrap_or_default();
        assert!(
            written == page,
            "The settings changed. Run this test with \
             FERREX_WRITE_REFERENCE=1 to update {}",
            path.display()
        );
    }
}
