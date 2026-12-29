//! Looking at settings, changing them, and applying the changes together.

use crate::{access, ask::Method, clock::Clock};
use ferrex_settings::{
    AUTOMATIC, Applies, Origin, Place, Value, catalog,
    change::{Change, Refusal},
    environment,
    wire::{
        ChangeRequest, HistoryEntry, SETTINGS, SettingView, SettingsView, Shape,
    },
};
use std::collections::BTreeMap;

/// What an empty value is called.
const NOTHING: &str = "Nothing";

/// The settings with what someone wants to change about them.
#[derive(Debug, Clone, Default)]
pub struct SettingsDesk {
    view: Option<SettingsView>,
    drafts: BTreeMap<String, Draft>,
    /// What the field of every setting shows.
    fields: BTreeMap<String, Field>,
    sending: bool,
    /// Whether the account may only look at them.
    read_only: bool,
}

/// A value as something that can be typed, and the unit of a plain number
/// there.
#[derive(Debug, Clone, Default, PartialEq)]
struct Field {
    text: String,
    unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Draft {
    /// What the server had when the change was begun.
    from: Option<Value>,
    to: To,
    /// Why it cannot be applied as it is.
    wrong: Option<String>,
    /// Whether it is on its way to the server.
    sent: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum To {
    /// Being typed. What cannot be read has no value.
    Typed(Option<Value>),
    Value(Value),
    /// Back to what the system declares, or to the default.
    Unset,
}

/// Where a value comes from, for the mark beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Nobody chose anything.
    Default,
    /// The system around the server declares it.
    Declared,
    /// Someone set it here.
    Set,
    /// It cannot be changed here.
    Locked,
    /// It was changed and not applied yet.
    Draft,
}

/// The footer shared by pages that can edit settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    /// Such as `2 changes not applied yet`.
    pub title: String,
    /// What applying them does.
    pub effect: String,
    /// Whether there are edits to discard.
    pub pending: bool,
    /// Whether they can be applied as they are.
    pub ready: bool,
}

/// One line of the list that explains a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    /// Which mark to put in front of it.
    pub mark: Mark,
    /// Such as `NixOS` or `Ferrex default`.
    pub name: String,
    /// The value.
    pub value: String,
    /// Whether it is the one that counts.
    pub counts: bool,
}

impl SettingsDesk {
    /// Settings that somebody may change, or only look at.
    pub fn new(may_change: bool) -> Self {
        Self {
            read_only: !may_change,
            ..Self::default()
        }
    }

    /// Whether this one can be changed from here.
    pub fn may_change(&self, setting: &SettingView) -> bool {
        !self.read_only
            && !setting.locked
            && setting.place == Place::Console
            && setting.shape != Shape::Unknown
    }

    /// Whether the server still goes on with an older value.
    pub fn is_waiting(&self, setting: &SettingView) -> bool {
        let mut all = self.view.iter().flat_map(|view| &view.waiting);
        all.any(|key| *key == setting.key)
    }

    /// When a change of it counts, or why the account cannot make one.
    pub fn when(&self, setting: &SettingView) -> String {
        if self.is_waiting(setting) {
            return "It was changed. The server uses the new value after its \
                    next restart."
                .into();
        }
        if self.read_only {
            let help = access::help(Method::Put, SETTINGS);
            return format!("Your account may not change it. {help}");
        }
        match setting.applies {
            Applies::AtOnce => "A change counts at once.",
            Applies::Restart => {
                "A change counts after the server's next restart."
            }
        }
        .into()
    }

    /// Takes in what the server says. Drafts stay, except where the server
    /// already has what they want.
    pub fn show(&mut self, view: SettingsView) {
        self.take_in(view, false);
    }

    /// Takes in what the server says once it made the changes.
    pub fn applied(&mut self, view: SettingsView) {
        self.sending = false;
        self.take_in(view, true);
    }

    fn take_in(&mut self, view: SettingsView, made: bool) {
        self.view = Some(view);
        let settled: Vec<String> = self
            .drafts
            .iter()
            .filter(|(key, draft)| {
                let now = self.setting(key);
                now.is_none_or(|now| draft.is_settled(now))
                    || (made && draft.sent)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in settled {
            self.drafts.remove(&key);
        }
        let sections = self.view.iter().flat_map(|view| &view.sections);
        let keys = sections.flat_map(|section| &section.settings);
        let keys: Vec<_> = keys.map(|setting| setting.key.clone()).collect();
        for key in keys {
            self.fill_in(&key);
        }
    }

    /// Writes a value into its field, unless somebody is typing there.
    fn fill_in(&mut self, key: &str) {
        let typed = self.drafts.get(key).map(|draft| &draft.to);
        if matches!(typed, Some(To::Typed(..))) {
            return;
        }
        let value = self.value(key);
        let shape = self.setting(key).map(|setting| &setting.shape);
        let field = shape.zip(value.as_ref());
        let field = field.map(|(shape, value)| Field::of(shape, value));
        self.fields
            .insert(key.to_owned(), field.unwrap_or_default());
    }

    /// What the server said last.
    pub fn view(&self) -> Option<&SettingsView> {
        self.view.as_ref()
    }

    /// One setting as the server has it.
    pub fn setting(&self, key: &str) -> Option<&SettingView> {
        let sections = &self.view.as_ref()?.sections;
        let mut all = sections.iter().flat_map(|section| &section.settings);
        all.find(|setting| setting.key == key)
    }

    /// The same, if it can be changed from here.
    fn changeable(&self, key: &str) -> Option<&SettingView> {
        self.setting(key).filter(|one| self.may_change(one))
    }

    /// Someone typed into a field.
    pub fn type_text(&mut self, key: &str, text: String) {
        let Some(setting) = self.changeable(key) else {
            return;
        };
        let unit = self.fields.get(key).and_then(|field| field.unit.clone());
        // `5` beside `minutes` is five minutes, and `90s` says it itself.
        let (measured, plain) = (is_measured(&setting.shape), is_plain(&text));
        let read = match &unit {
            _ if text.trim().is_empty() && is_automatic(&setting.shape) => {
                Ok(Value::from(AUTOMATIC))
            }
            Some(unit) if measured && plain && !text.trim().is_empty() => {
                read_text(setting, &format!("{} {unit}", text.trim()))
            }
            _ => read_text(setting, &text),
        };
        let from = setting.set.clone();
        let (value, wrong) = match read {
            Ok(value) => (Some(value), None),
            Err(why) => (None, Some(why)),
        };
        let same = value.is_some() && value == setting.value;
        let field = Field { text, unit };
        self.fields.insert(key.to_owned(), field);
        self.draft(key, from, To::Typed(value), wrong, same);
    }

    /// Makes the number in a field larger or smaller. A time such as `90s`
    /// stays as it is.
    pub fn step(&mut self, key: &str, steps: i32) {
        let Some(shape) = self.setting(key).map(|one| one.shape.clone()) else {
            return;
        };
        let text = self.text(key).trim();
        if is_measured(&shape) && !is_plain(text) {
            return;
        }
        let now = text.parse::<i64>().unwrap_or(0);
        let next = now.saturating_add(steps.into());
        let (least, most) = match shape {
            Shape::Number { min, max, .. } => (min, max),
            Shape::Time { .. } | Shape::Size { .. } => (1, i64::MAX),
            _ => return,
        };
        self.type_text(key, next.clamp(least, most).to_string());
    }

    /// Someone chose a value.
    pub fn choose(&mut self, key: &str, value: Value) {
        let Some(setting) = self.changeable(key) else {
            return;
        };
        let checked = catalog::find(key)
            .map_or(Ok(value.clone()), |known| known.kind.check(&value));
        let from = setting.set.clone();
        let same = setting.value.as_ref() == checked.as_ref().ok();
        let wrong = checked.as_ref().err().cloned();
        let value = checked.unwrap_or(value);
        self.draft(key, from, To::Value(value), wrong, same);
        self.fill_in(key);
    }

    /// Back to what the system declares, or to the default.
    pub fn unset(&mut self, key: &str) {
        let Some(setting) = self.changeable(key) else {
            return;
        };
        let from = setting.set.clone();
        let nothing_set = match &setting.secret {
            Some(_) => setting.origin != Origin::Set,
            None => from.is_none(),
        };
        self.draft(key, from, To::Unset, None, nothing_set);
        self.fill_in(key);
    }

    fn draft(
        &mut self,
        key: &str,
        from: Option<Value>,
        to: To,
        wrong: Option<String>,
        same: bool,
    ) {
        if same {
            self.drafts.remove(key);
        } else {
            let sent = false;
            let draft = Draft {
                from,
                to,
                wrong,
                sent,
            };
            self.drafts.insert(key.to_owned(), draft);
        }
    }

    /// Forgets one change, or all of them.
    pub fn discard(&mut self, key: Option<&str>) {
        let keys: Vec<String> = match key {
            Some(key) => vec![key.to_owned()],
            None => self.drafts.keys().cloned().collect(),
        };
        for key in keys {
            self.drafts.remove(&key);
            self.fill_in(&key);
        }
    }

    /// The text for a field: what is being typed, or the value in use.
    pub fn text(&self, key: &str) -> &str {
        self.fields.get(key).map_or("", |field| &field.text)
    }

    /// What to write into a field while it is empty: what counts then.
    pub fn unfilled(&self, key: &str) -> &str {
        let setting = self.setting(key);
        let says = setting.and_then(|one| one.default_says.as_deref());
        says.unwrap_or(NOTHING)
    }

    /// The unit to write beside a field, such as `minutes`. There is none
    /// while the text names one itself, as in `90s`.
    pub fn unit(&self, key: &str) -> Option<&str> {
        let field = self.fields.get(key)?;
        let measured = is_measured(&self.setting(key)?.shape);
        let unit = field.unit.as_deref();
        unit.filter(|_| !measured || is_plain(&field.text))
    }

    /// The value to show, with the change that is not applied yet.
    pub fn value(&self, key: &str) -> Option<Value> {
        let setting = self.setting(key)?;
        match self.drafts.get(key).map(|draft| &draft.to) {
            Some(To::Typed(value)) => value.clone(),
            Some(To::Value(value)) => Some(value.clone()),
            Some(To::Unset) => {
                setting.declared.clone().or_else(|| setting.default.clone())
            }
            None => setting.value.clone(),
        }
    }

    /// Why a change cannot be applied as it is.
    pub fn wrong(&self, key: &str) -> Option<&str> {
        self.drafts.get(key)?.wrong.as_deref()
    }

    /// Whether someone else changed a setting since a change was begun.
    pub fn changed_elsewhere(&self, key: &str) -> bool {
        let (draft, now) = (self.drafts.get(key), self.setting(key));
        let compared = draft.zip(now);
        compared.is_some_and(|(draft, now)| draft.from != now.set)
    }

    /// Where the shown value comes from.
    pub fn mark(&self, key: &str) -> Mark {
        if self.drafts.contains_key(key) {
            return Mark::Draft;
        }
        let Some(setting) = self.setting(key) else {
            return Mark::Default;
        };
        match setting.origin {
            _ if !self.may_change(setting) => Mark::Locked,
            Origin::Default => Mark::Default,
            Origin::Declared => Mark::Declared,
            Origin::Set => Mark::Set,
        }
    }

    /// The same in words.
    pub fn source(&self, key: &str) -> String {
        let by = self.declared_by();
        let setting = self.setting(key);
        let machine = setting.is_some_and(|one| one.place == Place::Machine);
        let locked = setting.is_some_and(|one| one.locked);
        match self.mark(key) {
            Mark::Default => "Default".into(),
            Mark::Declared => format!("From {by}"),
            Mark::Set => "Set here".into(),
            Mark::Locked if machine => "Only on the machine".into(),
            Mark::Locked if locked => format!("Locked by {by}"),
            Mark::Locked => "Read only".into(),
            Mark::Draft => "Not applied yet".into(),
        }
    }

    fn declared_by(&self) -> &str {
        let by = self
            .view
            .as_ref()
            .and_then(|view| view.declared_by.as_deref());
        by.unwrap_or("the system")
    }

    /// Every value that could count, the one that does first.
    pub fn layers(&self, key: &str) -> Vec<Layer> {
        let Some(setting) = self.setting(key) else {
            return Vec::new();
        };
        let mut layers = Vec::new();
        let mut add = |mark, name: String, value: Option<&Value>| {
            if let Some(value) = value {
                let value = match say(&setting.shape, value) {
                    none if none == NOTHING => self.unfilled(key).to_owned(),
                    value => value,
                };
                let counts = layers.is_empty();
                layers.push(Layer {
                    mark,
                    name,
                    value,
                    counts,
                });
            }
        };
        let draft = self.drafts.get(key).map(|draft| &draft.to);
        let drafted = match draft {
            Some(To::Value(value) | To::Typed(Some(value))) => Some(value),
            _ => None,
        };
        add(Mark::Draft, "This change".into(), drafted);
        let instead = setting.instead.as_ref();
        add(Mark::Default, "Used for now".into(), instead);
        let set = setting.set.as_ref().filter(|_| draft != Some(&To::Unset));
        let set = set.filter(|_| !setting.locked);
        add(Mark::Set, "Set here".into(), set);
        let by = self.declared_by().to_owned();
        add(Mark::Declared, by, setting.declared.as_ref());
        let default = "Ferrex default".to_owned();
        add(Mark::Default, default, setting.default.as_ref());
        layers
    }

    /// Keep the same footer before and after the first edit. An existing
    /// draft can also be finished while looking at another section.
    pub fn footer<'a>(
        &self,
        shown: impl IntoIterator<Item = &'a SettingView>,
    ) -> Option<Bar> {
        self.bar().or_else(|| {
            shown
                .into_iter()
                .any(|one| self.may_change(one))
                .then(|| Bar {
                    title: "No pending changes".into(),
                    effect: String::new(),
                    pending: false,
                    ready: false,
                })
        })
    }

    /// The changes to apply, if any.
    pub fn bar(&self) -> Option<Bar> {
        let count = self.drafts.len();
        if count == 0 {
            return None;
        }
        let title = match count {
            1 => "1 change not applied yet".into(),
            many => format!("{many} changes not applied yet"),
        };
        let wrong = self.drafts.iter().find_map(|(key, draft)| {
            Some((self.setting(key)?, draft.wrong.as_ref()?))
        });
        if let Some((setting, why)) = wrong {
            let effect = format!("{} {why}.", setting.title);
            return Some(Bar {
                title,
                effect,
                pending: true,
                ready: false,
            });
        }
        let later: Vec<&str> = self
            .drafts
            .keys()
            .filter_map(|key| self.setting(key))
            .filter(|setting| setting.applies == Applies::Restart)
            .map(|setting| setting.title.as_str())
            .collect();
        let effect = if self.sending {
            "Applying…".into()
        } else {
            match later[..] {
                [] => "It counts at once. Nothing restarts.".into(),
                [one] => format!("{one} counts after the next restart."),
                [one, two] => {
                    format!("{one} and {two} count after the next restart.")
                }
                _ => format!(
                    "{} of them count after the next restart.",
                    later.len()
                ),
            }
        };
        Some(Bar {
            title,
            effect,
            pending: true,
            ready: !self.sending,
        })
    }

    /// Whether changes are on their way to the server.
    pub fn is_sending(&self) -> bool {
        self.sending
    }

    /// Everything that is not applied yet, as the server wants it.
    pub fn apply(&mut self) -> Option<ChangeRequest> {
        if !self.bar()?.ready {
            return None;
        }
        self.sending = true;
        for draft in self.drafts.values_mut() {
            draft.sent = true;
        }
        let revision = self.view.as_ref().map(|view| view.revision);
        let changes = self.drafts.iter().map(|(key, draft)| Change {
            key: key.clone(),
            value: match &draft.to {
                To::Typed(value) => value.clone(),
                To::Value(value) => Some(value.clone()),
                To::Unset => None,
            },
        });
        Some(ChangeRequest {
            revision,
            changes: changes.collect(),
        })
    }

    /// The server did not make the changes. Nothing is lost.
    pub fn refused(&mut self, refused: Vec<Refusal>) {
        self.sending = false;
        for draft in self.drafts.values_mut() {
            draft.sent = false;
        }
        for Refusal { key, message } in refused {
            if let Some(draft) = self.drafts.get_mut(&key) {
                draft.wrong = Some(message);
            }
        }
    }

    /// The shown value as a line for a NixOS configuration.
    pub fn as_nix(&self, key: &str) -> Option<String> {
        let value = self.value(key)?;
        let written = match &value {
            Value::Switch(on) => on.to_string(),
            Value::Number(number) => number.to_string(),
            Value::Decimal(number) => format!("{number:?}"),
            Value::Text(text) => quoted(text, true),
            Value::List(texts) => {
                let texts = texts.iter().map(|text| quoted(text, true) + " ");
                format!("[ {}]", texts.collect::<String>())
            }
        };
        Some(format!("services.ferrex.settings.{key} = {written};"))
    }

    /// The shown value as an environment variable.
    pub fn as_variable(&self, key: &str) -> Option<String> {
        let name = self.setting(key).map_or_else(
            || catalog::find(key).map(environment::name),
            |setting| Some(setting.variable.clone()),
        )?;
        let value = match self.value(key)? {
            Value::Switch(on) => on.to_string(),
            Value::List(texts) => texts.join(","),
            value => value.to_string(),
        };
        Some(format!("{name}={}", quoted(&value, false)))
    }

    /// How to keep the shown value outside of this console: what to call that,
    /// and the text for it. Nobody should paste a secret there.
    pub fn elsewhere(&self, key: &str) -> Option<(&'static str, String)> {
        if self.setting(key)?.secret.is_some() {
            return None;
        }
        // Whoever declares settings in NixOS wants to declare this one there.
        let nix = self.declared_by().to_lowercase().contains("nix");
        Some(if nix {
            ("Keep it in your flake", self.as_nix(key)?)
        } else {
            ("As an environment variable", self.as_variable(key)?)
        })
    }

    /// The words for a way back from what was set here.
    pub fn way_back(&self, key: &str) -> Option<String> {
        if self.mark(key) != Mark::Set {
            return None;
        }
        let declared = self.setting(key)?.declared.is_some();
        let to = if declared {
            self.declared_by()
        } else {
            "the default"
        };
        Some(format!("Return to {to}"))
    }

    /// Settings that fit what someone types into the search, the best first.
    pub fn find(&self, wanted: &str) -> Vec<&SettingView> {
        let words: Vec<String> =
            wanted.split_whitespace().map(str::to_lowercase).collect();
        let Some(view) = self.view.as_ref().filter(|_| !words.is_empty())
        else {
            return Vec::new();
        };
        let mut found: Vec<(usize, &SettingView)> = view
            .sections
            .iter()
            .flat_map(|section| {
                section.settings.iter().map(move |one| (section, one))
            })
            .filter_map(|(section, one)| {
                let title = one.title.to_lowercase();
                let rest = [&one.help, &section.title, &one.variable];
                let rest = rest.map(|text| text.to_lowercase()).join(" ");
                let rank = |word: &String| {
                    if title.starts_with(word.as_str()) {
                        Some(0)
                    } else if title.contains(word.as_str()) {
                        Some(1)
                    } else if one.key.contains(word.as_str()) {
                        Some(2)
                    } else {
                        rest.contains(word.as_str()).then_some(4)
                    }
                };
                let ranks: Option<Vec<usize>> =
                    words.iter().map(rank).collect();
                Some((ranks?.into_iter().sum(), one))
            })
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, setting)| setting).collect()
    }
}

impl Draft {
    /// Whether the server already has what this wants.
    fn is_settled(&self, now: &SettingView) -> bool {
        let value = match &self.to {
            To::Unset => {
                return now.set.is_none() && now.origin != Origin::Set;
            }
            To::Value(value) | To::Typed(Some(value)) => value,
            To::Typed(None) => return false,
        };
        let Some(secret) = &now.secret else {
            return now.set.as_ref() == Some(value);
        };
        // Of a secret the server only tells how it ends, if it is long enough.
        let end = secret.ends_with.as_deref();
        end.is_some_and(|end| value.to_string().ends_with(end))
    }
}

const UNITS: [(&str, &str, &str); 9] = [
    ("ms", "millisecond", "milliseconds"),
    ("s", "second", "seconds"),
    ("m", "minute", "minutes"),
    ("h", "hour", "hours"),
    ("d", "day", "days"),
    ("KB", "KB", "KB"),
    ("MB", "MB", "MB"),
    ("GB", "GB", "GB"),
    ("TB", "TB", "TB"),
];

impl Field {
    fn of(shape: &Shape, value: &Value) -> Self {
        let text = value.to_string();
        match (shape, value) {
            (Shape::Number { unit, .. }, _) => Self {
                // An empty field says "automatic" itself.
                text: if text == AUTOMATIC {
                    String::new()
                } else {
                    text
                },
                unit: (!unit.is_empty()).then(|| unit.clone()),
            },
            (Shape::Time { .. } | Shape::Size { .. }, Value::Text(whole)) => {
                let digits = whole.find(|c: char| !c.is_ascii_digit());
                let (number, unit) = whole.split_at(digits.unwrap_or(0));
                let unit = UNITS.iter().find(|(u, ..)| *u == unit.trim());
                match unit {
                    Some((_, one, more)) => Self {
                        text: number.to_owned(),
                        unit: Some(
                            if number == "1" { *one } else { *more }.into(),
                        ),
                    },
                    // `1h 30m` has no single unit.
                    None => Self { text, unit: None },
                }
            }
            _ => Self { text, unit: None },
        }
    }
}

fn is_measured(shape: &Shape) -> bool {
    matches!(shape, Shape::Time { .. } | Shape::Size { .. })
}

/// Whether a text is only a number, so that it needs a unit beside it.
fn is_plain(text: &str) -> bool {
    text.trim().chars().all(|c| c.is_ascii_digit())
}

fn is_automatic(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Number {
            automatic: true,
            ..
        }
    )
}

/// What an earlier change did to a setting, who made it, and when.
pub fn step(
    setting: &SettingView,
    entry: &HistoryEntry,
    clock: &Clock,
) -> String {
    let step = entry.steps.iter().find(|step| step.key == setting.key);
    let to = match step {
        Some(step) if step.secret => "A new one".into(),
        Some(step) => step.to.as_ref().map_or_else(
            || "Back to the default".into(),
            |to| say(&setting.shape, to),
        ),
        None => String::new(),
    };
    format!("{to}, by {} {}", entry.by, clock.say(&entry.at))
}

/// Reads typed text the way the setting wants it.
fn read_text(setting: &SettingView, text: &str) -> Result<Value, String> {
    if let Some(known) = catalog::find(&setting.key) {
        return environment::read_value(known, text);
    }
    // A newer server knows this setting better than this console does, and
    // checks it.
    match &setting.shape {
        Shape::Number { .. } => {
            let number = text.trim().parse().map(Value::Number);
            number.map_err(|_| "has to be a whole number".into())
        }
        _ => Ok(Value::Text(text.trim().to_owned())),
    }
}

/// A value for people to read, with its unit.
pub fn say(shape: &Shape, value: &Value) -> String {
    match (shape, value) {
        (Shape::Number { unit, .. }, Value::Number(number))
            if !unit.is_empty() =>
        {
            format!("{number} {unit}")
        }
        (Shape::Choice { of }, Value::Text(text)) => {
            let entry = of.iter().find(|entry| entry.value == *text);
            entry.map_or_else(|| text.clone(), |entry| entry.title.clone())
        }
        (_, Value::Text(text)) if text.is_empty() => NOTHING.into(),
        (_, Value::List(texts)) if texts.is_empty() => NOTHING.into(),
        (_, Value::Switch(true)) => "On".into(),
        (_, Value::Switch(false)) => "Off".into(),
        (_, value) => {
            let text = value.to_string();
            let mut letters = text.chars();
            match letters.next() {
                Some(first) if text == AUTOMATIC => {
                    first.to_uppercase().chain(letters).collect()
                }
                _ => text,
            }
        }
    }
}

fn quoted(text: &str, always: bool) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:,@%+".contains(c);
    if !always && !text.is_empty() && text.chars().all(plain) {
        return text.to_owned();
    }
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for letter in text.chars() {
        // Nix and shells would replace what follows a dollar sign.
        if matches!(letter, '"' | '\\' | '$') {
            quoted.push('\\');
        }
        quoted.push(letter);
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::{
        Declared, Settings,
        catalog::{metadata::TMDB_KEY, scanning::WATCH_EVERY},
    };

    const EVERY: &str = "scanning.watch.every";
    const PORT: &str = "network.port";

    fn text(text: &str) -> Option<Value> {
        Some(Value::from(text))
    }

    /// A server on NixOS that checks its folders every two minutes.
    fn view(set: &[(&str, Value)], revision: u64) -> SettingsView {
        let mut declared = Declared {
            by: "NixOS".into(),
            ..Default::default()
        };
        declared.layer.set(WATCH_EVERY.setting(), text("2m"));
        declared.locked.insert("folders.media");
        let mut layer = ferrex_settings::Layer::default();
        for (key, value) in set {
            let setting = catalog::find(key).unwrap();
            layer.set(setting, Some(value.clone()));
        }
        let settings = Settings::new(declared, layer);
        SettingsView::new(&settings, &settings, revision, vec![], "/c".into())
    }

    fn desk() -> SettingsDesk {
        let mut desk = SettingsDesk::default();
        desk.show(view(&[], 1));
        desk
    }

    #[test]
    fn the_footer_stays_for_editable_settings_without_activating_an_empty_save()
    {
        let mut desk = desk();
        let footer =
            |desk: &SettingsDesk| desk.footer(desk.setting(EVERY)).unwrap();
        assert_eq!(desk.footer([]), None);
        let idle = footer(&desk);
        assert!(!idle.pending && !idle.ready);
        assert_eq!(desk.apply(), None);
        desk.type_text(EVERY, "5x".into());
        assert!(footer(&desk).pending && !footer(&desk).ready);
        desk.type_text(EVERY, "5".into());
        assert!(footer(&desk).ready);
        desk.discard(None);
        assert_eq!(footer(&desk), idle);
        desk.read_only = true;
        assert_eq!(desk.footer(desk.setting(EVERY)), None);
    }

    #[test]
    fn a_change_is_drafted_checked_and_applied_with_the_others() {
        let mut desk = desk();
        assert_eq!(desk.source(EVERY), "From NixOS");
        assert_eq!(desk.bar(), None);

        assert_eq!(
            (desk.text(EVERY), desk.unit(EVERY)),
            ("2", Some("minutes"))
        );
        desk.type_text(EVERY, "5x".into());
        assert_eq!(desk.text(EVERY), "5x", "typing is left alone");
        let bar = desk.bar().unwrap();
        assert!(!bar.ready);
        assert_eq!(
            bar.effect,
            "Time between checks has to be a time such as 30s or 5m."
        );
        assert_eq!(desk.apply(), None);

        desk.discard(None);
        desk.type_text(EVERY, "5".into());
        desk.type_text("metadata.region", "DE".into());
        assert_eq!(desk.source(EVERY), "Not applied yet");
        let bar = desk.bar().unwrap();
        assert_eq!(bar.title, "2 changes not applied yet");
        assert_eq!(
            bar.effect,
            "Time between checks counts after the next restart."
        );
        let request = desk.apply().unwrap();
        assert_eq!(request.revision, Some(1));
        assert_eq!(request.changes.len(), 2);
        assert_eq!(request.changes[1].value, text("5m"));
        assert_eq!(desk.apply(), None, "it is on its way");

        desk.type_text("metadata.language", "de-DE".into());
        let made = [(EVERY, "5m".into()), ("metadata.region", "DE".into())];
        desk.applied(view(&made, 2));
        assert_eq!(desk.source(EVERY), "Set here");
        assert_eq!(desk.bar().unwrap().title, "1 change not applied yet");
        desk.discard(None);
        assert_eq!(desk.bar(), None);
    }

    #[test]
    fn typing_the_value_in_use_is_no_change() {
        let mut desk = desk();
        desk.type_text(EVERY, "3m".into());
        desk.type_text(EVERY, "120s".into());
        assert_eq!(desk.bar(), None);
        desk.unset(EVERY);
        assert_eq!(desk.bar(), None, "nothing is set here");
    }

    #[test]
    fn a_number_keeps_its_unit_and_moves_with_the_arrow_keys() {
        let mut desk = desk();
        desk.step(EVERY, 3);
        assert_eq!(desk.value(EVERY), text("5m"));
        desk.type_text(EVERY, "90s".into());
        assert_eq!(desk.value(EVERY), text("1m 30s"));
        assert_eq!((desk.text(EVERY), desk.unit(EVERY)), ("90s", None));
        desk.step(EVERY, 1);
        assert_eq!(desk.text(EVERY), "90s", "the arrow keys count minutes");
        desk.type_text(EVERY, "7".into());
        assert_eq!(desk.unit(EVERY), Some("minutes"), "it is back");
        assert_eq!(desk.value(EVERY), text("7m"));
        desk.unset(EVERY);
        assert_eq!(
            (desk.text(EVERY), desk.unit(EVERY)),
            ("2", Some("minutes"))
        );

        desk.step(PORT, 100_000);
        assert_eq!(desk.value(PORT), Some(Value::Number(65_535)));
        desk.discard(None);
        let films = "conversion.at_once";
        assert_eq!((desk.text(films), desk.unit(films)), ("", Some("films")));
        desk.type_text(films, "2".into());
        assert_eq!(desk.value(films), Some(Value::Number(2)));
        desk.type_text(films, " ".into());
        assert_eq!(desk.bar(), None, "empty is automatic, as before");
    }

    #[test]
    fn what_was_drafted_survives_someone_elses_change() {
        let mut desk = desk();
        desk.type_text(EVERY, "5m".into());
        desk.show(view(&[(EVERY, "9m".into())], 2));
        assert!(desk.changed_elsewhere(EVERY));
        assert_eq!(desk.value(EVERY), text("5m"));
        desk.refused(vec![Refusal {
            key: EVERY.into(),
            message: "no".into(),
        }]);
        assert_eq!(desk.wrong(EVERY), Some("no"));
        assert!(!desk.bar().unwrap().ready);
    }

    #[test]
    fn the_explanation_lists_what_counts_first() {
        let mut desk = desk();
        desk.show(view(&[(EVERY, "9m".into())], 2));
        desk.type_text(EVERY, "5m".into());
        let said = |desk: &SettingsDesk| {
            let layers = desk.layers(EVERY).into_iter();
            layers
                .map(|l| format!("{} {}", l.name, l.value))
                .collect::<Vec<_>>()
        };
        let all = [
            "This change 5m",
            "Set here 9m",
            "NixOS 2m",
            "Ferrex default 30s",
        ];
        assert_eq!(said(&desk), all);
        desk.unset(EVERY);
        assert_eq!(said(&desk), all[2..]);
        assert_eq!(desk.value(EVERY), text("2m"));
        assert_eq!(desk.apply().unwrap().changes[0].value, None);
    }

    #[test]
    fn an_empty_setting_says_what_counts_then() {
        let mut view = view(&[], 1);
        let cache = "folders.cache";
        let mut all =
            view.sections.iter_mut().flat_map(|one| &mut one.settings);
        let one = all.find(|one| one.key == cache).unwrap();
        one.default_says = Some("/var/cache/ferrex".into());
        let mut desk = SettingsDesk::default();
        desk.show(view);
        assert_eq!(desk.text(cache), "");
        assert_eq!(desk.unfilled(cache), "/var/cache/ferrex");
        assert_eq!(desk.layers(cache)[0].value, "/var/cache/ferrex");
        assert_eq!(desk.unfilled("metadata.region"), "Nothing");
        assert_eq!(desk.layers("metadata.region")[0].value, "Nothing");
    }

    #[test]
    fn a_folder_that_does_not_work_is_shown_with_the_one_in_use() {
        let cache = "folders.cache";
        let mut view = view(&[(cache, "/ssd/cache".into())], 1);
        let mut all =
            view.sections.iter_mut().flat_map(|one| &mut one.settings);
        let one = all.find(|one| one.key == cache).unwrap();
        one.instead = text("/config/cache");
        let mut desk = SettingsDesk::default();
        desk.show(view);
        assert_eq!(desk.text(cache), "/ssd/cache", "it stays chosen");
        let layers = desk.layers(cache).into_iter();
        let said = layers.map(|one| (one.name, one.value, one.counts));
        let said = said.take(2).collect::<Vec<_>>();
        let expected = [
            ("Used for now", "/config/cache", true),
            ("Set here", "/ssd/cache", false),
        ];
        let expected = expected.map(|(name, value, counts)| {
            (name.to_owned(), value.to_owned(), counts)
        });
        assert_eq!(said, expected);
    }

    #[test]
    fn what_is_locked_cannot_even_be_drafted() {
        let mut desk = desk();
        for key in ["folders.media", "conversion.ffmpeg"] {
            desk.type_text(key, "/elsewhere".into());
            assert_eq!(desk.mark(key), Mark::Locked);
        }
        assert_eq!(desk.bar(), None);
        assert_eq!(desk.source("folders.media"), "Locked by NixOS");
        assert_eq!(desk.source("conversion.ffmpeg"), "Only on the machine");
    }

    #[test]
    fn a_value_that_is_not_in_use_yet_says_so() {
        let mut desk = desk();
        let said = |desk: &SettingsDesk| {
            let every = desk.setting(EVERY).unwrap();
            (desk.is_waiting(every), desk.when(every))
        };
        let (is_waiting, when) = said(&desk);
        assert!(!is_waiting && when.starts_with("A change"), "{when}");
        let mut changed = view(&[(EVERY, "5m".into())], 2);
        changed.waiting = vec![EVERY.into()];
        desk.show(changed);
        let (is_waiting, when) = said(&desk);
        assert!(is_waiting && when.starts_with("It was changed."), "{when}");
    }

    #[test]
    fn whoever_may_only_look_is_told_so() {
        let mut desk = SettingsDesk::new(false);
        desk.show(view(&[], 1));
        desk.type_text(EVERY, "5m".into());
        desk.choose(EVERY, "5m".into());
        desk.step(EVERY, 1);
        assert_eq!(desk.bar(), None);
        assert_eq!(desk.source(EVERY), "Read only");
        assert_eq!(desk.source("folders.media"), "Locked by NixOS");
        let said = desk.when(desk.setting(EVERY).unwrap());
        assert!(said.contains("\u{201c}Change settings\u{201d}"), "{said}");
    }

    #[test]
    fn a_new_secret_is_sent_and_then_forgotten() {
        let mut desk = desk();
        let key = TMDB_KEY.name();
        assert_eq!(desk.text(key), "");
        desk.type_text(key, "0123456789abcdef0123".into());
        assert!(desk.apply().is_some());
        desk.applied(view(&[(key, "0123456789abcdef0123".into())], 2));
        assert_eq!(desk.text(key), "");
        assert_eq!(desk.bar(), None);
        let secret = desk.setting(key).unwrap().secret.clone().unwrap();
        assert_eq!(secret.ends_with.as_deref(), Some("0123"));
    }

    #[test]
    fn a_secret_stays_in_its_field_while_somebody_types_it() {
        let mut desk = desk();
        let key = TMDB_KEY.name();
        // The server is asked again and again, and has another one.
        let other = || view(&[(key, "fedcba9876543210fedc".into())], 1);
        desk.show(other());
        desk.type_text(key, "0123".into());
        desk.show(other());
        assert_eq!(desk.text(key), "0123");
        // An answer from before the change says nothing about it.
        let whole = "0123456789abcdef0123";
        desk.type_text(key, whole.into());
        assert!(desk.apply().is_some());
        desk.show(other());
        assert!(desk.is_sending() && desk.bar().is_some());
        desk.applied(view(&[(key, whole.into())], 2));
        assert_eq!((desk.text(key), desk.bar()), ("", None));
    }

    #[test]
    fn a_value_can_be_taken_elsewhere() {
        let mut desk = desk();
        desk.type_text(EVERY, "5m".into());
        assert_eq!(
            desk.as_nix(EVERY).unwrap(),
            "services.ferrex.settings.scanning.watch.every = \"5m\";"
        );
        assert_eq!(
            desk.as_variable(EVERY).unwrap(),
            "FERREX__SCANNING__WATCH__EVERY=5m"
        );
        desk.type_text("scanning.files.skip_paths", "**/${x}/**, a b".into());
        assert_eq!(
            desk.as_nix("scanning.files.skip_paths").unwrap(),
            "services.ferrex.settings.scanning.files.skip_paths = \
             [ \"**/\\${x}/**\" \"a b\" ];"
        );
        assert_eq!(
            desk.as_nix(PORT).unwrap(),
            "services.ferrex.settings.network.port = 3000;"
        );
    }

    #[test]
    fn search_puts_the_title_before_the_explanation() {
        let desk = desk();
        assert_eq!(desk.find("port")[0].key, PORT);
        assert_eq!(desk.find("time checks")[0].key, EVERY);
        assert_eq!(desk.find("TMDB_KEY")[0].key, TMDB_KEY.name());
        assert!(desk.find("  ").is_empty());
        assert!(desk.find("submarine").is_empty());
    }
}
