//! What became of settings, for the record of changes.

use crate::infra::log::hide;
use ferrex_core::domain::server_changes::{Change, Target};
use ferrex_settings::{Setting, Settings, Value, catalog::SECTIONS};
use serde_json::{Map, json};

/// One change for each section, with the values in use before and after.
/// `words` say what was done, like `Changed settings`.
pub fn describe(
    action: &'static str,
    words: &str,
    before: &Settings,
    after: &Settings,
) -> Vec<Change> {
    let changed = before.differences(after);
    let sections = SECTIONS.iter().filter_map(|section| {
        let ours = changed.iter().filter(|setting| {
            setting.key.split('.').next() == Some(section.id)
        });
        let ours = ours.collect::<Vec<_>>();
        if ours.is_empty() {
            return None;
        }
        let titles = ours.iter().map(|setting| setting.title);
        let titles = titles.collect::<Vec<_>>().join(", ");
        let values = |settings: &Settings| {
            let values = ours.iter().map(|setting| {
                let value = shown(setting, settings.value(setting));
                (setting.key.to_owned(), value)
            });
            serde_json::Value::Object(values.collect::<Map<_, _>>())
        };
        let target = Target::settings(section.id, section.title);
        let summary = format!("{words} in {}: {titles}", section.title);
        let change = Change::new(action, target, summary);
        Some(change.before(values(before)).after(values(after)))
    });
    sections.collect()
}

/// A secret only tells whether there is one.
fn shown(setting: &Setting, value: Value) -> serde_json::Value {
    match value {
        Value::Text(text) if setting.kind.is_secret() => {
            (!text.is_empty()).then_some("(hidden)").into()
        }
        // An address can have a password in it.
        Value::Text(text) => hide(&text).into(),
        Value::List(texts) => texts.iter().map(|text| hide(text)).collect(),
        value => json!(value),
    }
}
