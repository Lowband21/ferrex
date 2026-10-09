//! Fixed provider diagnostics. No upstream prose, headers, or raw metadata may
//! cross this boundary into a user-visible error or a diagnostic capture.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureType {
    ContextLengthExceeded,
    MaxTokensExceeded,
    TokenLimitExceeded,
    StringTooLong,
    Authentication,
    PermissionDenied,
    PaymentRequired,
    RateLimitExceeded,
    ProviderOverloaded,
    ProviderUnavailable,
    InvalidRequest,
    InvalidPrompt,
    NotFound,
    PreconditionFailed,
    PayloadTooLarge,
    Unprocessable,
    ContentPolicyViolation,
    Refusal,
    InvalidImage,
    ImageTooLarge,
    ImageTooSmall,
    UnsupportedImageFormat,
    ImageNotFound,
    ImageDownloadFailed,
    Server,
    Timeout,
    Unmapped,
    #[serde(other)]
    Unknown,
}

impl ProviderFailureType {
    pub fn is_transient(self) -> bool {
        matches!(
            self,
            Self::RateLimitExceeded
                | Self::ProviderOverloaded
                | Self::ProviderUnavailable
                | Self::Server
                | Self::Timeout
        )
    }
    pub fn is_context_limit(self) -> bool {
        matches!(
            self,
            Self::ContextLengthExceeded
                | Self::MaxTokensExceeded
                | Self::TokenLimitExceeded
                | Self::StringTooLong
                | Self::PayloadTooLarge
        )
    }
    pub fn is_known(self) -> bool {
        !matches!(self, Self::Unknown | Self::Unmapped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureCategory {
    Authentication,
    PermissionDenied,
    PaymentRequired,
    RateLimited,
    Unavailable,
    Timeout,
    ContextLimit,
    InvalidRequest,
    NotFound,
    ContentPolicy,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailurePhase {
    CapabilityLookup,
    InferenceDispatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureStage {
    CapabilityLookup,
    Planning,
    Selection,
    Classification,
    Research,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureProvider {
    #[serde(rename = "openrouter")]
    OpenRouter,
    Openai,
    Typesafe,
    Nvidia,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMessageCategory {
    ContextLimit,
    RoutingPolicy,
    RoutingMaxPrice,
    RoutingParameters,
    RoutingNoEndpoints,
    ModelNotFound,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFailure {
    pub provider: ProviderFailureProvider,
    pub upstream_provider: ProviderFailureProvider,
    pub phase: ProviderFailurePhase,
    pub stage: ProviderFailureStage,
    pub category: ProviderFailureCategory,
    pub http_status: u16,
    pub effective_status: u16,
    pub error_code: Option<u16>,
    pub error_type: ProviderFailureType,
    pub message_category: ProviderMessageCategory,
    pub attempts: u32,
    pub usage_present: bool,
    pub cost_present: bool,
}

impl ProviderFailure {
    pub fn is_transient(&self) -> bool {
        matches!(
            self.category,
            ProviderFailureCategory::RateLimited
                | ProviderFailureCategory::Unavailable
                | ProviderFailureCategory::Timeout
        )
    }
    pub fn stops_paid_work(&self) -> bool {
        matches!(
            self.category,
            ProviderFailureCategory::Authentication
                | ProviderFailureCategory::PermissionDenied
                | ProviderFailureCategory::PaymentRequired
        )
    }
    pub fn is_context_limit(&self) -> bool {
        self.category == ProviderFailureCategory::ContextLimit
    }
}

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use ProviderFailureCategory as C;
        let message = match self.category {
            C::Authentication => "The model provider rejected its credentials",
            C::PermissionDenied => "The model provider denied access",
            C::PaymentRequired => {
                "The model provider's funding limit was reached"
            }
            C::RateLimited => "The model provider is temporarily rate limited",
            C::Unavailable => "The model provider is temporarily unavailable",
            C::Timeout => "The model provider timed out",
            C::ContextLimit => {
                "The model provider could not accept the request's context size"
            }
            C::InvalidRequest => {
                "The model provider rejected the request format"
            }
            C::NotFound => "The requested model route is unavailable",
            C::ContentPolicy => "The model provider declined the request",
            C::Unknown => {
                "The model provider rejected the request without a recognized reason"
            }
        };
        f.write_str(message)?;
        if self.effective_status >= 400 {
            write!(f, " (HTTP {})", self.effective_status)?;
        }
        if self.attempts > 1 {
            write!(f, " after {} attempts", self.attempts)?;
        }
        Ok(())
    }
}
