//! Bounded public failure information. Provider text is never part of this DTO.
use serde::{
    Deserialize, Deserializer, Serialize, Serializer, ser::SerializeStruct,
};
use std::fmt;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryFailureKind {
    OutputLimit,
    ContentFilter,
    ProviderOutput,
    ProviderUnavailable,
    Timeout,
    Cancelled,
    BudgetExceeded,
    Validation,
    AccessChanged,
    Interrupted,
    Internal,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryFailureStage {
    Planning,
    Research,
    Classification,
    Selection,
    Execution,
}

/// Fixed numeric fields only; unknown usage stays absent, never becomes zero.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryFailureDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryFailure {
    pub kind: DiscoveryFailureKind,
    pub stage: DiscoveryFailureStage,
    pub message: String,
    /// An explicit user retry may create a new request after fresh authority checks.
    /// This never authorizes automatic retry or provider dispatch.
    pub retryable: bool,
    pub details: DiscoveryFailureDetails,
}

impl DiscoveryFailureKind {
    fn message(self) -> &'static str {
        match self {
            Self::OutputLimit => {
                "The model reached its output limit before completing discovery."
            }
            Self::ContentFilter => {
                "The provider filtered the model's response. Edit the request before trying again."
            }
            Self::ProviderOutput => {
                "The model did not return a complete, valid discovery answer."
            }
            Self::ProviderUnavailable => {
                "The discovery provider was unavailable."
            }
            Self::Timeout => "Discovery reached its time limit.",
            Self::Cancelled => "Discovery was cancelled.",
            Self::BudgetExceeded => "The discovery allowance was reached.",
            Self::Validation => {
                "Discovery could not produce a valid result for this request."
            }
            Self::AccessChanged => {
                "Discovery access changed. Start a new request with current access."
            }
            Self::Interrupted => {
                "Discovery was interrupted. Saved progress remains available."
            }
            Self::Internal => {
                "Discovery stopped because of an internal failure."
            }
        }
    }
}

impl DiscoveryFailure {
    pub fn new(
        kind: DiscoveryFailureKind,
        stage: DiscoveryFailureStage,
        retryable: bool,
        details: DiscoveryFailureDetails,
    ) -> Self {
        Self {
            kind,
            stage,
            message: kind.message().into(),
            retryable,
            details,
        }
    }
    pub fn sanitized(&self) -> Self {
        Self::new(self.kind, self.stage, self.retryable, self.details.clone())
    }
}
impl fmt::Display for DiscoveryFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.message())
    }
}
// Even manually constructed or persisted failures cannot disclose arbitrary text.
impl Serialize for DiscoveryFailure {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut value = serializer.serialize_struct("DiscoveryFailure", 5)?;
        value.serialize_field("kind", &self.kind)?;
        value.serialize_field("stage", &self.stage)?;
        value.serialize_field("message", self.kind.message())?;
        value.serialize_field("retryable", &self.retryable)?;
        value.serialize_field("details", &self.details)?;
        value.end()
    }
}
impl<'de> Deserialize<'de> for DiscoveryFailure {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            kind: DiscoveryFailureKind,
            stage: DiscoveryFailureStage,
            retryable: bool,
            #[serde(default)]
            details: DiscoveryFailureDetails,
        }
        let value = Fields::deserialize(deserializer)?;
        Ok(Self::new(
            value.kind,
            value.stage,
            value.retryable,
            value.details,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failure_wire_and_display_never_expose_untrusted_provider_text_or_unknown_details()
     {
        let raw = serde_json::json!({"kind":"output_limit","stage":"planning","message":{"provider_body":"secret-provider"},"retryable":true,"details":{"max_output_tokens":4096,"attempts":2,"completion_tokens":5020,"provider_url":"secret-provider"}});
        let mut failure: DiscoveryFailure =
            serde_json::from_value(raw).unwrap();
        assert_eq!(failure.details.completion_tokens, Some(5020));
        assert!(failure.retryable);
        failure.message = "secret-provider".into();
        assert!(!failure.to_string().contains("secret-provider"));
        let serialized = serde_json::to_value(&failure).unwrap();
        assert!(!serialized.to_string().contains("secret-provider"));
        assert_eq!(serialized["message"], failure.kind.message());
        assert!(serialized["details"].get("provider_url").is_none());
        let again: DiscoveryFailure =
            serde_json::from_value(serialized).unwrap();
        assert_eq!(again.message, again.to_string());
        assert_eq!(again.details.completion_tokens, Some(5020));
    }
}
