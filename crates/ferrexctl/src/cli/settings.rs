//! The server's settings from the command line, for people without a console
//! at hand and for scripts.

use crate::store::{Author, ChangeError, Store, home};
use anyhow::{Result, bail};
use clap::Subcommand;
use ferrex_settings::{
    Applies, Level, Origin, Setting, Settings, Value, catalog, change::Change,
    environment, file,
};
use std::{fs, path::PathBuf};

/// Local settings operations available under `ferrexctl settings`.
#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// Show the settings that differ from their default
    List {
        /// Show every setting
        #[arg(long)]
        all: bool,
    },
    /// Show one setting, what it does and where its value comes from
    Get {
        /// Dotted setting name, such as `scanning.watch.every`.
        key: String,
    },
    /// Change a setting. A running server notices within seconds
    Set {
        /// Dotted name of the setting to override.
        key: String,
        /// New value in the setting's environment variable syntax.
        value: String,
    },
    /// Return to what the system declares, or to the default
    Unset {
        /// Dotted name of the override to remove.
        key: String,
    },
    /// Check a settings file without using it
    Check {
        /// Path to the TOML file to validate.
        file: PathBuf,
    },
}

/// Run a settings operation against the configured server folder.
pub fn run(command: SettingsCommand) -> Result<()> {
    match command {
        SettingsCommand::Check { file } => return check(&file),
        SettingsCommand::List { all } => list(&Store::open(home()), all),
        SettingsCommand::Get { key } => {
            show(&Store::open(home()).settings(), known(&key)?);
        }
        SettingsCommand::Set { key, value } => {
            let setting = known(&key)?;
            let value = environment::read_value(setting, &value);
            let value = value
                .map_err(|why| anyhow::anyhow!("{} {why}", setting.title))?;
            change(setting, Some(value))?;
        }
        SettingsCommand::Unset { key } => change(known(&key)?, None)?,
    }
    Ok(())
}

fn known(key: &str) -> Result<&'static Setting> {
    let Some(setting) = catalog::find(key) else {
        match catalog::nearest(key) {
            Some(near) => bail!("There is no `{key}`. Did you mean `{near}`?"),
            None => bail!("There is no setting `{key}`"),
        }
    };
    Ok(setting)
}

fn change(setting: &'static Setting, value: Option<Value>) -> Result<()> {
    let store = Store::open(home());
    let change = Change {
        key: setting.key.into(),
        value,
    };
    let user = std::env::var("SUDO_USER").or_else(|_| std::env::var("USER"));
    let name = user.map_or("ferrexctl".into(), |u| format!("{u}, ferrexctl"));
    match store.change(None, &[change], &Author { id: None, name }) {
        Ok(checked) => {
            show(&checked.settings, setting);
            if checked.needs_restart() {
                println!("It counts after the server has been restarted.");
            }
            Ok(())
        }
        Err(ChangeError::Refused(refused)) => {
            let said = refused.iter().map(|one| {
                let title = catalog::find(&one.key).map_or("", |s| s.title);
                format!("{title} {}", one.message)
            });
            bail!("{}", said.collect::<Vec<_>>().join("\n"))
        }
        Err(error) => Err(error.into()),
    }
}

fn list(store: &Store, all: bool) {
    let settings = store.settings();
    println!("# {}", store.home().display());
    for section in catalog::SECTIONS {
        let wanted = section.settings.iter().filter(|setting| {
            all || settings.origin(setting) != Origin::Default
        });
        for setting in wanted {
            let from = match settings.origin(setting) {
                Origin::Default => "default",
                Origin::Declared => &*settings.declared().by,
                Origin::Set => "set",
            };
            println!(
                "{} = {}  ({from})",
                setting.key,
                shown(&settings, setting)
            );
        }
    }
    for problem in store.problems() {
        eprintln!("{}: {}", problem.place, problem.message);
    }
}

fn show(settings: &Settings, setting: &Setting) {
    println!("{}: {}", setting.title, shown(settings, setting));
    println!("{}", setting.help);
    let by = &settings.declared().by;
    let mut notes = vec![match settings.origin(setting) {
        Origin::Default => "It is the default.".to_owned(),
        Origin::Declared => format!("It comes from {by}."),
        Origin::Set => "It was set here.".to_owned(),
    }];
    if settings.is_locked(setting) {
        notes.push(format!("It is locked by {by}."));
    }
    if setting.applies == Applies::Restart {
        notes.push("A change counts after a restart.".to_owned());
    }
    if setting.level == Level::Advanced {
        notes.push("Few servers need another value.".to_owned());
    }
    println!("{}", notes.join(" "));
}

fn shown(settings: &Settings, setting: &Setting) -> String {
    let value = settings.value(setting).to_string();
    match (value.is_empty(), setting.kind.is_secret()) {
        (true, _) => "nothing".into(),
        (false, true) => "a secret".into(),
        (false, false) => value,
    }
}

fn check(path: &PathBuf) -> Result<()> {
    let name = path.file_name().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy();
    let problems = match file::read(&fs::read_to_string(path)?, &name) {
        Ok(reading) => reading.problems,
        Err(problem) => vec![problem],
    };
    for problem in &problems {
        eprintln!("{}: {}", problem.place, problem.message);
    }
    if !problems.is_empty() {
        bail!("The settings have {} mistakes", problems.len());
    }
    Ok(())
}
