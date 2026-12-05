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

/// Server-selected validation or planning boundary. These codes never contain
/// model-authored predicate identities, excerpts or arbitrary error strings.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryFailureReason {
    PlanSchema,
    PlanStructure,
    ClauseMappings,
    UnusedPredicates,
    UnknownPredicates,
    MissingSemantics,
    ImmutableFilters,
    UnresolvedEntity,
    UnboundExpression,
    CreditScope,
    MediaKindScope,
    ToolExpression,
    ToolContract,
    ContextBound,
    ModelDispatchBound,
    ValidationRepairBound,
}

impl DiscoveryFailureReason {
    fn message(self) -> &'static str {
        match self {
            Self::PlanSchema => {
                "The model did not return the required discovery plan format."
            }
            Self::PlanStructure => {
                "The model returned an incomplete or invalid discovery plan."
            }
            Self::ClauseMappings => {
                "The model couldn't link every search condition to your request."
            }
            Self::UnusedPredicates => {
                "The model left some search conditions out of its plan."
            }
            Self::UnknownPredicates => {
                "The model's plan refers to search conditions it did not define."
            }
            Self::MissingSemantics => {
                "The model left out qualities you asked for."
            }
            Self::ImmutableFilters => {
                "The model changed filters you had already set."
            }
            Self::UnresolvedEntity => {
                "The discovery plan could not verify a requested person's or work's identity."
            }
            Self::UnboundExpression => {
                "The model used a search filter that Ferrex had not verified."
            }
            Self::CreditScope => {
                "The discovery plan did not preserve the requested acting or credit scope."
            }
            Self::MediaKindScope => {
                "The discovery plan did not preserve the requested movie or series scope."
            }
            Self::ToolExpression => {
                "The model could not prepare a valid catalog search."
            }
            Self::ToolContract => {
                "The model requested an unsupported discovery action."
            }
            Self::ContextBound => {
                "Discovery planning reached its context limit before returning a valid plan."
            }
            Self::ModelDispatchBound => {
                "Discovery planning reached its model-call limit before returning a valid plan."
            }
            Self::ValidationRepairBound => {
                "The model still could not produce a valid search plan after its repair attempts."
            }
        }
    }
}

/// Fixed numeric fields and allowlisted provider diagnostics only; unknown usage stays absent.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryFailureDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_failure: Option<crate::domain::intelligence::ProviderFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_repairs: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_dispatches: Option<u16>,
    /// Distinct predicates lacking a clause mapping, not inferred prose clauses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_clause_mappings: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unused_predicates: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown_predicates: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_entities: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unbound_filters: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryFailure {
    pub kind: DiscoveryFailureKind,
    pub stage: DiscoveryFailureStage,
    /// Omission preserves the serialized content of pre-reason failures.
    pub reason: Option<DiscoveryFailureReason>,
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
                "Discovery was interrupted before it completed."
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
        let message = details
            .provider_failure
            .as_ref()
            .map_or_else(|| kind.message().to_owned(), ToString::to_string);
        Self {
            kind,
            stage,
            reason: None,
            message,
            retryable,
            details,
        }
    }
    pub fn sanitized(&self) -> Self {
        let mut value = Self::new(
            self.kind,
            self.stage,
            self.retryable,
            self.details.clone(),
        );
        if let Some(reason) = self.reason {
            value = value.with_reason(reason);
        }
        value
    }
    pub fn with_reason(mut self, reason: DiscoveryFailureReason) -> Self {
        self.reason = Some(reason);
        self.message = reason.message().into();
        self
    }
    fn safe_message(&self) -> std::borrow::Cow<'static, str> {
        if let Some(reason) = self.reason {
            return reason.message().into();
        }
        self.details.provider_failure.as_ref().map_or_else(
            || self.kind.message().into(),
            |failure| failure.to_string().into(),
        )
    }
}
impl fmt::Display for DiscoveryFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.safe_message())
    }
}
// Even manually constructed or persisted failures cannot disclose arbitrary text.
impl Serialize for DiscoveryFailure {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut value = serializer.serialize_struct(
            "DiscoveryFailure",
            5 + usize::from(self.reason.is_some()),
        )?;
        value.serialize_field("kind", &self.kind)?;
        value.serialize_field("stage", &self.stage)?;
        if let Some(reason) = self.reason {
            value.serialize_field("reason", &reason)?;
        }
        value.serialize_field("message", &self.safe_message())?;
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
            #[serde(default)]
            reason: Option<DiscoveryFailureReason>,
            retryable: bool,
            #[serde(default)]
            details: DiscoveryFailureDetails,
        }
        let value = Fields::deserialize(deserializer)?;
        let mut failure =
            Self::new(value.kind, value.stage, value.retryable, value.details);
        if let Some(reason) = value.reason {
            failure = failure.with_reason(reason);
        }
        Ok(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_provider_failure_survives_public_roundtrip_without_upstream_prose()
    {
        let raw = serde_json::json!({
            "kind":"provider_unavailable", "stage":"classification",
            "message":"private provider body", "retryable":false,
            "details":{"provider_failure":{
                "provider":"openrouter", "upstream_provider":"typesafe",
                "phase":"inference_dispatch", "stage":"classification",
                "category":"context_limit", "http_status":400,
                "effective_status":400, "error_code":400,
                "error_type":"context_length_exceeded",
                "message_category":"context_limit", "attempts":2,
                "usage_present":false, "cost_present":false,
                "raw":"private credential and prompt"
            }}
        });
        let failure: DiscoveryFailure = serde_json::from_value(raw).unwrap();
        let encoded = serde_json::to_value(failure.sanitized()).unwrap();
        assert!(encoded["message"].as_str().unwrap().contains("HTTP 400"));
        assert!(encoded["message"].as_str().unwrap().contains("2 attempts"));
        assert_eq!(
            encoded["details"]["provider_failure"]["category"],
            "context_limit"
        );
        assert!(!encoded.to_string().contains("private"));
        let decoded: DiscoveryFailure =
            serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.message, decoded.to_string());
        assert!(!decoded.retryable);
    }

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

    #[test]
    fn planning_reason_is_fixed_and_survives_sanitization_without_rewriting_old_failure_wire()
     {
        let old = serde_json::json!({"kind":"validation","stage":"planning","message":"Discovery could not produce a valid result for this request.","retryable":false,"details":{}});
        let historical: DiscoveryFailure =
            serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(historical.sanitized()).unwrap(), old);
        let mut failure =
            historical.with_reason(DiscoveryFailureReason::ClauseMappings);
        failure.details.validation_repairs = Some(2);
        failure.details.model_dispatches = Some(8);
        failure.details.missing_clause_mappings = Some(1);
        failure.message = "private model clause and provider response".into();
        let encoded = serde_json::to_value(failure.sanitized()).unwrap();
        assert_eq!(encoded["reason"], "clause_mappings");
        assert_eq!(encoded["details"]["validation_repairs"], 2);
        assert_eq!(encoded["details"]["model_dispatches"], 8);
        assert!(!encoded.to_string().contains("private"));
        let decoded: DiscoveryFailure =
            serde_json::from_value(encoded).unwrap();
        assert_eq!(
            decoded.reason,
            Some(DiscoveryFailureReason::ClauseMappings)
        );
        assert_eq!(decoded.message, decoded.to_string());
        assert_eq!(decoded.details.missing_clause_mappings, Some(1));
    }
}
