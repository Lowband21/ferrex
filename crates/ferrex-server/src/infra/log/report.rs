//! A text about the server for someone who helps.
//!
//! Its owner posts it in a forum or an issue, so it names nobody: keys and
//! passwords never reach the log, and accounts and addresses are numbered.
//! So are the machines from private settings, such as a relay, which the log
//! names at each start.

use super::{keep::keeper, secrets};
use crate::infra::{app_state::AppState, http_app::release_version};
use chrono::{SecondsFormat, Utc};
use ferrex_console::health::Weight;
use ferrex_settings::{Origin, Settings, Value, catalog};
use std::{
    fmt::Write as _,
    fs,
    net::{IpAddr, SocketAddr},
    path::Path,
};
use url::Url;

/// How many lines of the log to take along.
const LINES: usize = 3_000;

/// Writes the report.
pub async fn write(state: &AppState) -> String {
    let mut out = String::new();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let _ = write!(
        out,
        "Ferrex server report, {now}\n\n\
         Keys and passwords are left out. Accounts and addresses are \
         numbered instead of named.\nFile names are included, because they \
         are often the cause.\n"
    );

    heading(&mut out, "Server");
    let started = state
        .started_at()
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let _ = writeln!(out, "Version   {}", release_version());
    let _ = writeln!(out, "Started   {started}");
    let _ = writeln!(out, "System    {}", system());
    let postgres = state.postgres();
    let database = sqlx::query_scalar!(r#"SELECT version() AS "version!""#)
        .fetch_one(postgres.pool())
        .await
        .unwrap_or_else(|error| format!("does not answer: {error}"));
    let _ = writeln!(out, "Database  {database}");

    heading(&mut out, "Needs attention");
    let needs = state.needs().list(|_| true);
    if needs.is_empty() {
        out.push_str("Nothing\n");
    }
    for need in needs {
        let weight = match need.weight {
            Weight::Notice => "Notice",
            Weight::Attention => "Attention",
            Weight::Trouble => "Trouble",
        };
        let (since, title) = (need.since, need.title);
        let _ =
            writeln!(out, "{weight} since {since}: {title}. {}", need.detail);
    }

    heading(&mut out, "Settings that differ from their defaults");
    settings(&mut out, &state.settings());

    heading(&mut out, "Libraries");
    match state.unit_of_work().libraries.list_libraries().await {
        Ok(libraries) if libraries.is_empty() => out.push_str("None\n"),
        Ok(libraries) => {
            for library in libraries {
                let _ = writeln!(
                    out,
                    "{:?}, {} folders, {}",
                    library.library_type,
                    library.paths.len(),
                    if library.enabled {
                        "in use"
                    } else {
                        "switched off"
                    }
                );
            }
        }
        Err(error) => {
            let _ = writeln!(out, "cannot be read: {error}");
        }
    }

    heading(&mut out, "Log");
    for line in keeper().latest(LINES) {
        out.push_str(&line.plain().replace('\n', "\n    "));
        out.push('\n');
    }

    let people = state.unit_of_work().users.get_all_users().await;
    let mut people: Vec<Vec<String>> = match people {
        Ok(users) => users
            .into_iter()
            .map(|user| {
                let names = [Some(user.username), Some(user.display_name)];
                names.into_iter().chain([user.email]).flatten().collect()
            })
            .collect(),
        // Without the names nobody can tell where they are in the log.
        Err(_) => {
            return "The accounts cannot be read, so this report \
                          could name them. Try again.\n"
                .into();
        }
    };
    // A key names who made it, also when their account is gone.
    let connections = state.connections().now();
    let makers = connections.keys.values().filter_map(|k| k.made_by.as_ref());
    people.extend(makers.map(|by| vec![by.name.clone()]));
    let machines = machines(&state.settings());
    without_names(&secrets::hide(&out), people, machines)
}

fn heading(out: &mut String, title: &str) {
    let _ = write!(out, "\n{title}\n{}\n", "-".repeat(title.len()));
}

fn settings(out: &mut String, settings: &Settings) {
    let mut any = false;
    for setting in catalog::settings() {
        let from = match settings.origin(setting) {
            Origin::Default => continue,
            Origin::Declared => settings.declared().by.as_str(),
            Origin::Set => "the console",
        };
        any = true;
        let _ = if setting.is_private() {
            writeln!(out, "{} is set, from {from}", setting.key)
        } else {
            let value = settings.value(setting);
            writeln!(out, "{} = {value}, from {from}", setting.key)
        };
    }
    if !any {
        out.push_str("None\n");
    }
}

/// The machines that private settings name, as in `films.example.org`.
fn machines(settings: &Settings) -> Vec<String> {
    let private = catalog::settings().filter(|one| one.is_private());
    let texts = private.flat_map(|one| match settings.value(one) {
        Value::Text(text) => vec![text],
        Value::List(texts) => texts,
        _ => Vec::new(),
    });
    let names = texts.filter_map(|text| {
        let has_scheme = text.contains("://");
        let scheme = if has_scheme { "" } else { "http://" };
        let url = Url::parse(&format!("{scheme}{text}")).ok()?;
        Some(url.host_str()?.to_owned())
    });
    // Without a dot, a name is also an ordinary word. Numbers are found anyway.
    let is_name =
        |name: &String| name.contains('.') && name.parse::<IpAddr>().is_err();
    names.filter(is_name).collect()
}

fn system() -> String {
    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let release = read("/etc/os-release");
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or("unknown system", |name| name.trim_matches('"'));
    let kernel = read("/proc/sys/kernel/osrelease");
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let container = ["/.dockerenv", "/run/.containerenv"]
        .iter()
        .any(|path| Path::new(path).exists());
    format!(
        "{name}, Linux {}, {}, {threads} threads{}",
        kernel.trim(),
        std::env::consts::ARCH,
        if container { ", in a container" } else { "" }
    )
}

/// Numbers people, machines and addresses. The same one always gets the same
/// number.
fn without_names(
    text: &str,
    people: Vec<Vec<String>>,
    machines: Vec<String>,
) -> String {
    let people = people.into_iter().zip(1..).flat_map(|(names, i)| {
        names.into_iter().map(move |name| (name, Some(i)))
    });
    let machines = machines.into_iter().map(|name| (name, None));
    let mut names: Vec<(String, Option<usize>)> = people
        .chain(machines)
        .map(|(name, i)| (name.trim().to_lowercase(), i))
        // Two letters are in every other word.
        .filter(|(name, _)| name.chars().count() > 2)
        .collect();
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));

    let mut addresses: Vec<String> = Vec::new();
    let mut number = |address: String| {
        let known = addresses.iter().position(|one| *one == address);
        1 + known.unwrap_or_else(|| {
            addresses.push(address);
            addresses.len() - 1
        })
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut before = ' ';
    while let Some(next) = rest.chars().next() {
        if !before.is_alphanumeric() {
            let name = names.iter().find_map(|(name, i)| {
                let end = starts_with(rest, name)?;
                let after = rest[end..].chars().next().unwrap_or(' ');
                (!after.is_alphanumeric()).then_some((end, *i))
            });
            if let Some((end, person)) = name {
                let _ = match person {
                    Some(i) => write!(out, "[person {i}]"),
                    None => {
                        let i = number(rest[..end].to_lowercase());
                        write!(out, "[address {i}]")
                    }
                };
                before = ']';
                rest = &rest[end..];
                continue;
            }
            if let Some((end, address, port)) = address(rest) {
                let i = number(address.to_string());
                let _ = write!(out, "[address {i}]{port}");
                before = ']';
                rest = &rest[end..];
                continue;
            }
        }
        out.push(next);
        before = next;
        rest = &rest[next.len_utf8()..];
    }
    out
}

/// Where a lowercase name ends that the text starts with in any case.
fn starts_with(text: &str, name: &str) -> Option<usize> {
    let mut wanted = name.chars();
    let mut expected = wanted.next();
    for (at, character) in text.char_indices() {
        for lower in character.to_lowercase() {
            if Some(lower) != expected {
                return None;
            }
            expected = wanted.next();
        }
        if expected.is_none() {
            return Some(at + character.len_utf8());
        }
    }
    None
}

/// The address that a text starts with, where it ends, and its port.
fn address(text: &str) -> Option<(usize, IpAddr, String)> {
    let part = |c: char| c.is_ascii_hexdigit() || matches!(c, '.' | ':');
    let open = text.starts_with('[');
    let end = if open {
        // `[2001:db8::1]:4000`
        let close = text.find(']')? + 1;
        let port = text[close..].find(|c: char| !part(c));
        close + port.unwrap_or(text.len() - close)
    } else {
        text.find(|c: char| !part(c)).unwrap_or(text.len())
    };
    // A sentence or a list goes on after an address.
    let end = text[..end].trim_end_matches(['.', ':']).len();
    let word = &text[..end];
    let harmless =
        |address: &IpAddr| address.is_loopback() || address.is_unspecified();
    if let Ok(address) = word.parse::<IpAddr>() {
        return (!harmless(&address)).then(|| (end, address, String::new()));
    }
    let socket = word.parse::<SocketAddr>().ok()?;
    let port = format!(":{}", socket.port());
    (!harmless(&socket.ip())).then(|| (end, socket.ip(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::{Declared, Layer};

    #[test]
    fn a_private_setting_is_only_known_to_be_there() {
        let mut set = Layer::default();
        for (setting, value) in [
            (catalog::metadata::REGION.setting(), Value::from("DE")),
            (
                catalog::network::ADDRESS.setting(),
                Value::from("https://muellers.example"),
            ),
            (
                catalog::remote::ADDRESSES.setting(),
                Value::List(vec![
                    "muellers.example:33111".into(),
                    "192.0.2.7:33111".into(),
                ]),
            ),
        ] {
            set.set(setting, Some(value));
        }
        let mut out = String::new();
        let set = Settings::new(Declared::default(), set);
        assert_eq!(machines(&set), ["muellers.example"; 2]);
        settings(&mut out, &set);
        assert_eq!(
            out,
            "metadata.region = DE, from the console\n\
             network.address is set, from the console\n\
             remote.addresses is set, from the console\n"
        );
    }

    #[test]
    fn nobody_is_named() {
        let people = vec![
            vec!["anna".into(), "Anna Müller".into(), "am@example.org".into()],
            vec!["bo".into(), "Bo".into()],
            // Whoever made a key may have an account or none any more.
            vec!["Anna Müller".into()],
            vec!["Cleo".into()],
            vec!["Cleo".into()],
        ];
        let text = "ANNA MÜLLER signed in from 192.0.2.7:4411 as anna\n\
                    annabelle.mkv, joanna, 2001:db8::1 and [2001:db8::1]:80.\n\
                    am@example.org again from 192.0.2.7, 127.0.0.1:3000 \
                    listens at 12:30:45, version 1.2.3\n\
                    https://Films.example.org/a does not answer.\n\
                    Cleo, who made it, is no administrator now";
        let clean = "[person 1] signed in from [address 1]:4411 as [person 1]\n\
                     annabelle.mkv, joanna, [address 2] and [address 2]:80.\n\
                     [person 1] again from [address 1], 127.0.0.1:3000 \
                     listens at 12:30:45, version 1.2.3\n\
                     https://[address 3]/a does not answer.\n\
                     [person 4], who made it, is no administrator now";
        let machines = vec!["films.example.org".into()];
        assert_eq!(without_names(text, people, machines), clean);
    }
}
