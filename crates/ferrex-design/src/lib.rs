//! Bounded design interchange for native previews, independent of either UI toolkit.
//! This is a documented DTCG-style subset, not an arbitrary Penpot/DTCG converter.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::Path,
};

pub mod background;
pub mod codegen;
pub mod look;
pub mod palette;
pub mod publication;
pub mod wallpaper;
pub use publication::{CurrentDesign, PublishedDesign, publish};

pub const SCHEMA_VERSION: u32 = 1;
pub type Result<T> = std::result::Result<T, DesignError>;

#[derive(Debug)]
pub struct DesignError(pub String);
impl fmt::Display for DesignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DesignError {}
impl From<std::io::Error> for DesignError {
    fn from(value: std::io::Error) -> Self {
        Self(value.to_string())
    }
}
impl From<serde_json::Error> for DesignError {
    fn from(value: serde_json::Error) -> Self {
        Self(value.to_string())
    }
}
fn require(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(DesignError(message.into()))
    }
}
fn identifier(value: &str, context: &str) -> Result<()> {
    require(
        !value.is_empty()
            && value.len() <= 128
            && value != "."
            && value != ".."
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        format!(
            "{context}: expected 1–128 ASCII letters, digits, dots, hyphens or underscores (not '.' or '..')"
        ),
    )
}
fn schema(version: u32) -> Result<()> {
    require(
        version == SCHEMA_VERSION,
        format!(
            "unsupported schema_version {version}; expected {SCHEMA_VERSION}"
        ),
    )
}
fn read<T: for<'a> Deserialize<'a>>(path: impl AsRef<Path>) -> Result<T> {
    let path = path.as_ref();
    let data = fs::read(path)
        .map_err(|e| DesignError(format!("{}: {e}", path.display())))?;
    serde_json::from_slice(&data)
        .map_err(|e| DesignError(format!("{}: {e}", path.display())))
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Desktop,
    DesktopTenfoot,
    AndroidMobile,
    AndroidTv,
    /// Built on the shared core in Phase 3 (D4); resolves the base tokens today.
    Ios,
}
impl Platform {
    pub const ALL: [Self; 5] = [
        Self::Desktop,
        Self::DesktopTenfoot,
        Self::AndroidMobile,
        Self::AndroidTv,
        Self::Ios,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::DesktopTenfoot => "desktop_tenfoot",
            Self::AndroidMobile => "android_mobile",
            Self::AndroidTv => "android_tv",
            Self::Ios => "ios",
        }
    }
}
impl std::str::FromStr for Platform {
    type Err = DesignError;
    fn from_str(value: &str) -> Result<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == value)
            .ok_or_else(|| DesignError(format!("unknown platform '{value}'; use desktop, desktop_tenfoot, android_mobile, android_tv or ios")))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceProvenance {
    pub kind: String,
    pub reference: String,
    pub revision: String,
}
impl SourceProvenance {
    pub fn validate(&self) -> Result<()> {
        for (key, value) in [
            ("kind", &self.kind),
            ("reference", &self.reference),
            ("revision", &self.revision),
        ] {
            require(
                !value.trim().is_empty(),
                format!("source.{key} must identify the design source"),
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DesignToken {
    #[serde(rename = "$type")]
    pub token_type: String,
    #[serde(rename = "$value")]
    pub value: Value,
    #[serde(
        rename = "$description",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DesignBundle {
    pub schema_version: u32,
    pub revision: String,
    pub source: SourceProvenance,
    pub tokens: BTreeMap<String, DesignToken>,
    #[serde(default)]
    pub platform_overrides: BTreeMap<Platform, BTreeMap<String, DesignToken>>,
}

impl DesignBundle {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let bundle: Self = read(path)?;
        bundle.validate()?;
        Ok(bundle)
    }
    pub fn validate(&self) -> Result<()> {
        for platform in Platform::ALL {
            self.resolve(platform)?;
        }
        Ok(())
    }
    pub fn resolve(&self, platform: Platform) -> Result<ResolvedDesignBundle> {
        schema(self.schema_version)?;
        identifier(&self.revision, "revision")?;
        self.source.validate()?;
        require(!self.tokens.is_empty(), "bundle.tokens must not be empty")?;
        let mut tokens = self.tokens.clone();
        for (override_platform, overrides) in &self.platform_overrides {
            for (name, token) in overrides {
                let base = self.tokens.get(name).ok_or_else(|| {
                    DesignError(format!(
                        "{}.{} override has no base token",
                        override_platform.as_str(),
                        name
                    ))
                })?;
                require(
                    base.token_type == token.token_type,
                    format!(
                        "{}.{} override changes type {} to {}",
                        override_platform.as_str(),
                        name,
                        base.token_type,
                        token.token_type
                    ),
                )?;
            }
        }
        if let Some(overrides) = self.platform_overrides.get(&platform) {
            tokens.extend(overrides.clone());
        }
        let mut resolved = ResolvedDesignBundle {
            schema_version: SCHEMA_VERSION,
            revision: self.revision.clone(),
            source: self.source.clone(),
            platform,
            colors: BTreeMap::new(),
            dimensions: BTreeMap::new(),
            numbers: BTreeMap::new(),
            durations_ms: BTreeMap::new(),
            font_families: BTreeMap::new(),
        };
        let mut cache = BTreeMap::new();
        for (name, token) in &tokens {
            identifier(name, "token name")?;
            let value =
                resolve_value(name, &tokens, &mut Vec::new(), &mut cache)?;
            let error = |message: &str| {
                DesignError(format!(
                    "{} token '{name}': {message}",
                    token.token_type
                ))
            };
            match token.token_type.as_str() {
                "color" => {
                    let value = value.as_str().ok_or_else(|| {
                        error("expected #RRGGBB or #RRGGBBAA")
                    })?;
                    resolved.colors.insert(
                        name.clone(),
                        normalize_color(value).map_err(|e| error(&e.0))?,
                    );
                }
                "dimension" => {
                    resolved.dimensions.insert(
                        name.clone(),
                        unit_value(&value, "logical", 16384.0)
                            .map_err(|e| error(&e.0))?,
                    );
                }
                "number" => {
                    resolved.numbers.insert(
                        name.clone(),
                        numeric(&value, -1_000_000.0, 1_000_000.0)
                            .map_err(|e| error(&e.0))?,
                    );
                }
                "duration" => {
                    resolved.durations_ms.insert(
                        name.clone(),
                        unit_value(&value, "ms", 60000.0)
                            .map_err(|e| error(&e.0))?,
                    );
                }
                "fontFamily" => {
                    let family = value.as_str().ok_or_else(|| {
                        error("expected a single font family string")
                    })?;
                    require(
                        !family.trim().is_empty() && family.len() <= 128,
                        error("font family must contain 1–128 characters").0,
                    )?;
                    resolved
                        .font_families
                        .insert(name.clone(), family.to_owned());
                }
                unsupported => {
                    return Err(error(&format!(
                        "unsupported type '{unsupported}'; supported: color, dimension, number, duration, fontFamily; export a supported primitive or leave this property in the native component contract"
                    )));
                }
            }
        }
        resolved.validate()?;
        Ok(resolved)
    }
}

fn resolve_value(
    name: &str,
    tokens: &BTreeMap<String, DesignToken>,
    stack: &mut Vec<String>,
    cache: &mut BTreeMap<String, Value>,
) -> Result<Value> {
    if let Some(value) = cache.get(name) {
        return Ok(value.clone());
    }
    require(
        stack.len() < 128,
        format!("alias chain for '{name}' exceeds 128 tokens"),
    )?;
    if stack.iter().any(|item| item == name) {
        stack.push(name.to_owned());
        return Err(DesignError(format!(
            "token alias cycle: {}",
            stack.join(" -> ")
        )));
    }
    let token = tokens
        .get(name)
        .ok_or_else(|| DesignError(format!("unknown token alias '{name}'")))?;
    stack.push(name.to_owned());
    let value = if let Some(alias) = token
        .value
        .as_str()
        .and_then(|v| v.strip_prefix('{'))
        .and_then(|v| v.strip_suffix('}'))
    {
        let target = tokens.get(alias).ok_or_else(|| {
            DesignError(format!(
                "token '{name}' refers to missing token '{alias}'"
            ))
        })?;
        require(
            token.token_type == target.token_type,
            format!(
                "token '{name}' ({}) aliases '{alias}' ({}): alias types must match",
                token.token_type, target.token_type
            ),
        )?;
        resolve_value(alias, tokens, stack, cache)?
    } else {
        token.value.clone()
    };
    stack.pop();
    cache.insert(name.to_owned(), value.clone());
    Ok(value)
}

fn numeric(value: &Value, min: f32, max: f32) -> Result<f32> {
    let value = value.as_f64().ok_or_else(|| {
        DesignError(
            "expected a finite numeric value, not an expression or string"
                .into(),
        )
    })?;
    require(
        value.is_finite() && value >= min as f64 && value <= max as f64,
        format!("numeric value must be between {min} and {max}"),
    )?;
    Ok(value as f32)
}
fn unit_value(value: &Value, unit: &str, max: f32) -> Result<f32> {
    let object = value.as_object().ok_or_else(|| {
        DesignError(format!(
            "expected {{\"value\": number, \"unit\": \"{unit}\"}}"
        ))
    })?;
    require(
        object.len() == 2
            && object.get("unit").and_then(Value::as_str) == Some(unit),
        format!(
            "expected only value and unit='{unit}'; perform platform unit conversion in the adapter"
        ),
    )?;
    numeric(object.get("value").unwrap_or(&Value::Null), 0.0, max)
}
fn normalize_color(value: &str) -> Result<String> {
    require(
        (value.len() == 7 || value.len() == 9)
            && value.starts_with('#')
            && value[1..].bytes().all(|c| c.is_ascii_hexdigit()),
        "expected #RRGGBB or #RRGGBBAA in sRGB; named colors and wide-gamut objects need explicit conversion",
    )?;
    Ok(if value.len() == 7 {
        format!("{}FF", value.to_uppercase())
    } else {
        value.to_uppercase()
    })
}

/// Renderer-neutral JSON output. Layout dimensions are logical pixels / Android dp;
/// `font.size.*` dimensions use Android sp when bound by the Android adapter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResolvedDesignBundle {
    pub schema_version: u32,
    pub revision: String,
    pub source: SourceProvenance,
    pub platform: Platform,
    pub colors: BTreeMap<String, String>,
    pub dimensions: BTreeMap<String, f32>,
    pub numbers: BTreeMap<String, f32>,
    pub durations_ms: BTreeMap<String, f32>,
    pub font_families: BTreeMap<String, String>,
}
impl ResolvedDesignBundle {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let bundle: Self = read(path)?;
        bundle.validate()?;
        Ok(bundle)
    }
    pub fn validate(&self) -> Result<()> {
        schema(self.schema_version)?;
        identifier(&self.revision, "revision")?;
        self.source.validate()?;
        let mut names = BTreeSet::new();
        for name in self
            .colors
            .keys()
            .chain(self.dimensions.keys())
            .chain(self.numbers.keys())
            .chain(self.durations_ms.keys())
            .chain(self.font_families.keys())
        {
            identifier(name, "token name")?;
            require(
                names.insert(name),
                format!(
                    "resolved token '{name}' occurs in more than one type map"
                ),
            )?;
        }
        require(!names.is_empty(), "resolved bundle contains no tokens")?;
        for (name, value) in &self.colors {
            require(
                normalize_color(value)? == *value && value.len() == 9,
                format!("resolved color '{name}' must be canonical #RRGGBBAA"),
            )?;
        }
        for (kind, values, min, max) in [
            ("dimension", &self.dimensions, 0.0, 16384.0),
            ("number", &self.numbers, -1_000_000.0, 1_000_000.0),
            ("duration", &self.durations_ms, 0.0, 60000.0),
        ] {
            for (name, value) in values {
                require(
                    value.is_finite() && *value >= min && *value <= max,
                    format!(
                        "{kind} '{name}' must be finite and within {min}..={max}"
                    ),
                )?;
            }
        }
        for (name, value) in &self.font_families {
            require(
                !value.trim().is_empty() && value.len() <= 128,
                format!("font family '{name}' must contain 1–128 characters"),
            )?;
        }
        Ok(())
    }
    pub fn expect_revision(&self, revision: &str) -> Result<()> {
        require(
            self.revision == revision,
            format!(
                "stale design bundle: expected revision '{revision}', received '{}'",
                self.revision
            ),
        )
    }
    pub fn color(&self, name: &str) -> Option<[f32; 4]> {
        let value = self.colors.get(name)?;
        if value.len() != 9 || !value.is_ascii() {
            return None;
        }
        let mut channels = [0.0; 4];
        for (index, channel) in channels.iter_mut().enumerate() {
            *channel =
                u8::from_str_radix(&value[1 + index * 2..3 + index * 2], 16)
                    .ok()? as f32
                    / 255.0;
        }
        Some(channels)
    }
    pub fn dimension(&self, name: &str) -> Option<f32> {
        self.dimensions.get(name).copied()
    }
    pub fn number(&self, name: &str) -> Option<f32> {
        self.numbers.get(name).copied()
    }
    pub fn duration_ms(&self, name: &str) -> Option<f32> {
        self.durations_ms.get(name).copied()
    }
    pub fn font_family(&self, name: &str) -> Option<&str> {
        self.font_families.get(name).map(String::as_str)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoryState {
    pub id: String,
    pub label: String,
    pub component_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixture: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum StoryTransitionKind {
    User,
    ReviewerOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoryReturnGuard {
    /// Pop the actual immediate caller; this never creates a new history frame.
    pub history_previous_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoryTransition {
    pub from: String,
    pub event: String,
    pub to: String,
    /// Omission means unclassified, never implicitly a user action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StoryTransitionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_only: Option<bool>,
    /// Named effect for review; this is not an executable command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<StoryReturnGuard>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoryContract {
    pub schema_version: u32,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub intent: String,
    pub platforms: Vec<Platform>,
    #[serde(default)]
    pub platform_inputs: BTreeMap<Platform, Vec<String>>,
    pub initial_state: String,
    pub states: Vec<StoryState>,
    pub transitions: Vec<StoryTransition>,
    pub acceptance: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authority_contract: BTreeMap<String, Vec<String>>,
}
impl StoryContract {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let story: Self = read(path)?;
        story.validate()?;
        Ok(story)
    }
    pub fn validate(&self) -> Result<()> {
        schema(self.schema_version)?;
        identifier(&self.id, "story id")?;
        require(
            !self.title.trim().is_empty(),
            "story title must not be empty",
        )?;
        require(
            !self.platforms.is_empty(),
            "story must name at least one platform",
        )?;
        require(
            self.platforms.iter().collect::<BTreeSet<_>>().len()
                == self.platforms.len(),
            "story platforms must be unique",
        )?;
        for (platform, inputs) in &self.platform_inputs {
            require(
                self.platforms.contains(platform),
                format!(
                    "inputs for undeclared story platform '{}'",
                    platform.as_str()
                ),
            )?;
            require(
                !inputs.is_empty()
                    && inputs.iter().all(|input| !input.trim().is_empty()),
                format!(
                    "platform '{}' needs nonempty input actions",
                    platform.as_str()
                ),
            )?;
        }
        require(
            !self.acceptance.is_empty()
                && self.acceptance.iter().all(|a| !a.trim().is_empty()),
            "story must include nonempty acceptance criteria",
        )?;
        require(
            self.recovery.iter().all(|note| !note.trim().is_empty()),
            "story recovery notes must not be empty",
        )?;
        for (authority, rules) in &self.authority_contract {
            identifier(authority, "authority contract section")?;
            require(
                !rules.is_empty()
                    && rules.iter().all(|rule| !rule.trim().is_empty()),
                format!(
                    "authority contract '{authority}' needs nonempty rules"
                ),
            )?;
        }
        let mut states = BTreeSet::new();
        for state in &self.states {
            identifier(&state.id, "state id")?;
            require(
                states.insert(&state.id),
                format!("duplicate story state '{}'", state.id),
            )?;
            require(
                !state.label.trim().is_empty(),
                format!("state '{}' needs a label", state.id),
            )?;
            for component in &state.component_ids {
                identifier(component, "component id")?;
            }
        }
        require(
            states.contains(&self.initial_state),
            format!("unknown initial state '{}'", self.initial_state),
        )?;
        let mut edges: BTreeMap<(&String, &String), BTreeSet<Option<&String>>> =
            BTreeMap::new();
        for edge in &self.transitions {
            require(
                matches!(
                    (&edge.kind, edge.reviewer_only),
                    (None, None)
                        | (Some(StoryTransitionKind::User), Some(false))
                        | (
                            Some(StoryTransitionKind::ReviewerOutcome),
                            Some(true)
                        )
                ),
                format!(
                    "transition '{}' requires consistent kind and reviewer_only",
                    edge.event
                ),
            )?;
            if let Some(recovery) = &edge.recovery {
                identifier(recovery, "transition recovery effect")?;
            }
            let caller = edge
                .guard
                .as_ref()
                .map(|guard| &guard.history_previous_state);
            if let Some(caller) = caller {
                require(
                    caller == &edge.to && states.contains(caller),
                    format!(
                        "return guard for '{}' must name its target state",
                        edge.event
                    ),
                )?;
                require(
                    self.transitions.iter().any(|entry| {
                        entry.from == *caller
                            && entry.to == edge.from
                            && entry.guard.is_none()
                    }),
                    format!(
                        "return guard for '{}' needs an entry from caller '{caller}'",
                        edge.event
                    ),
                )?;
            }
            require(
                states.contains(&edge.from) && states.contains(&edge.to),
                format!(
                    "transition {} --{}--> {} references an unknown state",
                    edge.from, edge.event, edge.to
                ),
            )?;
            require(
                !edge.event.trim().is_empty(),
                "transition event must not be empty",
            )?;
            let guards = edges.entry((&edge.from, &edge.event)).or_default();
            require(
                (guards.is_empty()
                    || (caller.is_some() && !guards.contains(&None)))
                    && guards.insert(caller),
                format!(
                    "ambiguous event '{}' from state '{}'",
                    edge.event, edge.from
                ),
            )?;
        }
        let mut reached = BTreeSet::from([&self.initial_state]);
        loop {
            let before = reached.len();
            for edge in &self.transitions {
                if reached.contains(&edge.from) {
                    reached.insert(&edge.to);
                }
            }
            if before == reached.len() {
                break;
            }
        }
        require(
            reached.len() == states.len(),
            format!(
                "story '{}' has states unreachable from '{}'",
                self.id, self.initial_state
            ),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComponentMapping {
    pub component_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub penpot_object_id: Option<String>,
    #[serde(default)]
    pub native_paths: Vec<String>,
    #[serde(default)]
    pub story_ids: Vec<String>,
    #[serde(default)]
    pub fixture_ids: Vec<String>,
    #[serde(default)]
    pub capture_paths: Vec<String>,
    pub code_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DesignManifest {
    pub schema_version: u32,
    pub bundle_revision: String,
    pub source: SourceProvenance,
    pub story_ids: Vec<String>,
    pub component_ids: Vec<String>,
    #[serde(default)]
    pub mappings: Vec<ComponentMapping>,
    #[serde(default)]
    pub unsupported_properties: Vec<String>,
}
impl DesignManifest {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        read(path)
    }
    pub fn validate(
        &self,
        bundle: &DesignBundle,
        stories: &[StoryContract],
    ) -> Result<()> {
        schema(self.schema_version)?;
        self.source.validate()?;
        require(
            self.bundle_revision == bundle.revision,
            format!(
                "stale manifest: revision '{}' does not match bundle '{}'",
                self.bundle_revision, bundle.revision
            ),
        )?;
        require(
            self.source == bundle.source,
            "manifest source provenance does not match the bundle",
        )?;
        require(
            self.unsupported_properties
                .iter()
                .all(|v| !v.trim().is_empty()),
            "unsupported_properties entries must describe the excluded property",
        )?;
        let mut components = BTreeSet::new();
        for id in &self.component_ids {
            identifier(id, "manifest component id")?;
            require(
                components.insert(id),
                format!("duplicate manifest component '{id}'"),
            )?;
        }
        let mut ids = BTreeSet::new();
        for story in stories {
            story.validate()?;
            require(
                ids.insert(&story.id),
                format!("duplicate story '{}'", story.id),
            )?;
            for state in &story.states {
                for component in &state.component_ids {
                    require(
                        components.contains(component),
                        format!(
                            "story '{}' state '{}' references unmapped component '{component}'",
                            story.id, state.id
                        ),
                    )?;
                }
            }
        }
        let mut mapped = BTreeSet::new();
        for mapping in &self.mappings {
            require(
                components.contains(&mapping.component_id),
                format!(
                    "mapping references undeclared component '{}'",
                    mapping.component_id
                ),
            )?;
            require(
                mapped.insert(&mapping.component_id),
                format!(
                    "duplicate mapping for component '{}'",
                    mapping.component_id
                ),
            )?;
            require(
                !mapping.code_revision.trim().is_empty(),
                format!(
                    "mapping '{}' requires code_revision",
                    mapping.component_id
                ),
            )?;
            if let Some(id) = &mapping.penpot_object_id {
                require(
                    !id.trim().is_empty(),
                    "penpot_object_id must not be empty when supplied",
                )?;
            }
            if let Some(boundary) = &mapping.boundary {
                require(
                    !boundary.trim().is_empty(),
                    "mapping boundary must not be empty when supplied",
                )?;
            }
            for id in &mapping.story_ids {
                require(
                    ids.contains(id),
                    format!(
                        "mapping '{}' refers to unknown story '{id}'",
                        mapping.component_id
                    ),
                )?;
            }
            for id in &mapping.fixture_ids {
                identifier(id, "fixture id")?;
            }
            for path in
                mapping.native_paths.iter().chain(&mapping.capture_paths)
            {
                require(
                    !path.trim().is_empty(),
                    "mapping paths must not be empty",
                )?;
            }
        }
        require(
            self.story_ids.iter().collect::<BTreeSet<_>>() == ids
                && self.story_ids.len() == ids.len(),
            "manifest story_ids must exactly match the supplied stories",
        )
    }
}
