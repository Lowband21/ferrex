//! Server-owned Discovery routing settings. Credentials and budget paths never cross this API.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryModelOverride {
    pub model: String,
    pub provider: String,
}
impl DiscoveryModelOverride {
    pub fn validate(&self) -> Result<(), &'static str> {
        fn slug(value: &str, max: usize) -> bool {
            !value.is_empty()
                && value.len() <= max
                && value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-/:".contains(&c))
                && value
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != "..")
        }
        if !slug(&self.model, 256)
            || !self.model.contains('/')
            || !slug(&self.provider, 128)
            || self.model.starts_with("openai/gpt-6-astra")
        {
            return Err(
                "Enter a supported model ID and exact provider tag without whitespace or URL parameters.",
            );
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryEffectiveModels {
    pub planning: DiscoveryModelOverride,
    pub selection: DiscoveryModelOverride,
    pub research: DiscoveryModelOverride,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryModelSettingsResponse {
    pub version: u16,
    pub revision: i64,
    pub enabled: bool,
    #[serde(rename = "override")]
    pub model_override: Option<DiscoveryModelOverride>,
    pub effective: DiscoveryEffectiveModels,
    pub updated_at: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryModelSettingsUpdate {
    pub expected_revision: i64,
    #[serde(rename = "override", deserialize_with = "required_override")]
    pub model_override: Option<DiscoveryModelOverride>,
}
fn required_override<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<DiscoveryModelOverride>, D::Error> {
    Option::<DiscoveryModelOverride>::deserialize(deserializer)
}
impl DiscoveryModelSettingsUpdate {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.expected_revision < 0 || self.expected_revision == i64::MAX {
            return Err(
                "Discovery settings revision is invalid. Reload the server settings.",
            );
        }
        self.model_override
            .as_ref()
            .map_or(Ok(()), DiscoveryModelOverride::validate)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_requires_explicit_override_and_rejects_unbounded_or_routing_injection()
     {
        assert!(
            serde_json::from_str::<DiscoveryModelSettingsUpdate>(
                r#"{"expected_revision":0}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<DiscoveryModelSettingsUpdate>(
                r#"{"expected_revision":0,"override":null,"api_key":"secret"}"#
            )
            .is_err()
        );
        let reset: DiscoveryModelSettingsUpdate =
            serde_json::from_str(r#"{"expected_revision":0,"override":null}"#)
                .unwrap();
        assert!(reset.validate().is_ok());
        for model in [
            "",
            "vendor/../model",
            "https://host/model",
            "vendor/model?key=secret",
            "vendor/model\n",
            "openai/gpt-6-astra",
            &format!("vendor/{}", "x".repeat(256)),
        ] {
            assert!(
                DiscoveryModelOverride {
                    model: model.into(),
                    provider: "provider".into()
                }
                .validate()
                .is_err(),
                "{model}"
            );
        }
        assert!(
            DiscoveryModelOverride {
                model: "vendor/model:free".into(),
                provider: "provider/fast".into()
            }
            .validate()
            .is_ok()
        );
    }
}
