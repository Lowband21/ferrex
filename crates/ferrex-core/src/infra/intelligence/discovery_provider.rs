//! Opt-in discovery providers. Decisions and chat use distinct typed transports;
//! all stages share the same durable experiment ledger and server credential.

mod jev;
pub mod parallel;
#[cfg(feature = "database")]
mod qwen;
mod router;
#[cfg(feature = "database")]
pub use qwen::QwenDiscovery;

use std::{env, fmt, path::PathBuf, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::discovery_budget::DiscoveryBudgetSnapshot;
use crate::domain::intelligence::{
    IntelligenceProviderError, IntelligenceProviderResult,
};

pub use jev::{
    DiscoveryClassificationRequest, DiscoveryClassificationResponse,
    DiscoveryCriterion, DiscoveryCriterionJudgment,
    DiscoveryMissingValueStatus, PreparedDiscoveryClassification,
    prepare_classification,
};
pub use router::{
    DiscoveryChatTurnRequest, DiscoveryChatTurnResponse, DiscoveryReadOnlyTool,
    DiscoveryResearchRequest, DiscoveryResearchResponse,
    DiscoverySourceExcerpt, DiscoveryToolCall,
};

pub const JEV_SNAPSHOT: &str = "typesafe/jev-1.13-20260917";
pub const SUPER_MODEL: &str = "nvidia/nemotron-3-super-120b-a12b:free";
pub const ASTRA_MODEL: &str = "openai/gpt-6-astra";
pub const DEFAULT_HOSTED_MODEL: &str = "inception/mercury-3";
pub const DEFAULT_HOSTED_PROVIDER: &str = "inception";
// Retained for OpenAI-specific transport compatibility and historical fixtures.
pub const LUNA_MODEL: &str = "openai/gpt-6-luna";
/// Marks only final content JSON/schema rejection, after route and tool checks.
/// A selector may use it for its separately bounded same-packet correction.
pub const DISCOVERY_FINAL_RESULT_ERROR_PREFIX: &str =
    "Discovery final result rejected: ";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryGenerationStage {
    Planning,
    Selection,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryModelProfile {
    Super,
    Astra,
    #[serde(rename = "luna")]
    Hosted,
}

/// Routing is chosen by server configuration, never by a model or browser DTO.
#[derive(Debug, Clone)]
pub struct DiscoveryStageSettings {
    pub model: String,
    pub provider: String,
}

impl Default for DiscoveryStageSettings {
    fn default() -> Self {
        Self {
            model: SUPER_MODEL.into(),
            provider: "nvidia".into(),
        }
    }
}

#[derive(Clone)]
pub struct DiscoveryReliabilityProviderConfig {
    pub evaluation_policy:
        crate::api::types::semantic_discovery::DiscoveryEvaluationPolicy,
    pub api_key: String,
    /// Optional distinct management credential for accounts whose credits
    /// endpoint rejects ordinary inference keys. Never sent to inference.
    pub credits_api_key: Option<String>,
    pub budget_ledger: PathBuf,
    pub research_cache: PathBuf,
    /// Admit only the configured hosted profile; never relabel Super.
    pub hosted_only: bool,
    pub planning: DiscoveryStageSettings,
    pub selection: DiscoveryStageSettings,
    pub research: DiscoveryStageSettings,
    pub request_timeout: Duration,
    pub max_retries: u32,
    pub workers: usize,
}

impl fmt::Debug for DiscoveryReliabilityProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoveryReliabilityProviderConfig")
            .field("api_key_configured", &!self.api_key.trim().is_empty())
            .field("budget_ledger", &self.budget_ledger)
            .field("hosted_only", &self.hosted_only)
            .field("planning", &self.planning)
            .field("selection", &self.selection)
            .field("research", &self.research)
            .field("workers", &self.workers)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct DiscoveryReliabilityProvider {
    inner: Arc<router::RouterClient>,
}

impl fmt::Debug for DiscoveryReliabilityProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoveryReliabilityProvider")
            .finish_non_exhaustive()
    }
}

impl DiscoveryReliabilityProvider {
    pub fn new(
        config: DiscoveryReliabilityProviderConfig,
    ) -> IntelligenceProviderResult<Self> {
        if !config.evaluation_policy.valid() {
            return Err(invalid("Invalid server discovery evaluation policy"));
        }
        Ok(Self {
            inner: Arc::new(router::RouterClient::new(config)?),
        })
    }

    /// Disabled unless the server explicitly enables the experiment. The ledger
    /// path is mandatory: no stage or process can accidentally get a fresh $10.
    pub fn from_env() -> IntelligenceProviderResult<Option<Self>> {
        if !env::var("FERREX_DISCOVERY_RELIABILITY_ENABLED")
            .is_ok_and(|v| matches!(v.as_str(), "true" | "1"))
        {
            return Ok(None);
        }
        let path = env::var("FERREX_DISCOVERY_API_KEY_FILE").map_err(|_| {
            not_configured(
                "existing discovery server credential file is required",
            )
        })?;
        let api_key = std::fs::read_to_string(path).map_err(|_| {
            not_configured("discovery credential file could not be read")
        })?;
        let budget_ledger = PathBuf::from(
            env::var("FERREX_DISCOVERY_RELIABILITY_BUDGET_LEDGER").map_err(
                |_| {
                    not_configured(
                        "shared discovery experiment ledger is required",
                    )
                },
            )?,
        );
        let research_cache = budget_ledger
            .parent()
            .ok_or_else(|| invalid("invalid budget ledger path"))?
            .join("research-cache");
        let hosted_only = Self::configured_hosted_only()?;
        let stage = Self::configured_stage;
        Self::new(DiscoveryReliabilityProviderConfig {
            evaluation_policy: crate::api::types::semantic_discovery::DiscoveryEvaluationPolicy {
                version: 1,
                candidate_window: env_number("FERREX_DISCOVERY_CANDIDATE_WINDOW", 96_usize)?,
                research_requests_per_operation: env_number("FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION", 8_usize)?,
            },
            api_key,
            credits_api_key: env::var("FERREX_DISCOVERY_CREDITS_API_KEY_FILE")
                .ok()
                .map(|path| {
                    std::fs::read_to_string(path).map_err(|_| {
                        not_configured(
                            "credits credential file could not be read",
                        )
                    })
                })
                .transpose()?,
            budget_ledger,
            research_cache,
            hosted_only,
            planning: stage("PLANNING")?,
            selection: stage("SELECTION")?,
            research: stage("RESEARCH")?,
            request_timeout: Duration::from_secs(90),
            max_retries: env_number(
                "FERREX_DISCOVERY_RELIABILITY_MAX_RETRIES",
                1_u32,
            )?,
            workers: env_number(
                "FERREX_DISCOVERY_RELIABILITY_WORKERS",
                4_usize,
            )?,
        })
        .map(Some)
    }

    pub fn evaluation_policy(
        &self,
    ) -> crate::api::types::semantic_discovery::DiscoveryEvaluationPolicy {
        self.inner.config.evaluation_policy
    }

    pub fn hosted_only(&self) -> bool {
        self.inner.config.hosted_only
    }

    pub fn configured_hosted_only() -> IntelligenceProviderResult<bool> {
        if env::var_os("FERREX_DISCOVERY_RELIABILITY_HOSTED_ONLY").is_some() {
            env_bool("FERREX_DISCOVERY_RELIABILITY_HOSTED_ONLY", true)
        } else {
            // Existing deployments keep their routing policy during upgrades.
            env_bool("FERREX_DISCOVERY_RELIABILITY_LUNA_ONLY", true)
        }
    }

    pub fn configured_stage(
        name: &str,
    ) -> IntelligenceProviderResult<DiscoveryStageSettings> {
        #[cfg(feature = "database")]
        if QwenDiscovery::configured() {
            return Ok(QwenDiscovery::settings());
        }
        let settings = DiscoveryStageSettings {
            model: env::var(format!(
                "FERREX_DISCOVERY_RELIABILITY_{name}_MODEL"
            ))
            .unwrap_or_else(|_| DEFAULT_HOSTED_MODEL.into()),
            provider: env::var(format!(
                "FERREX_DISCOVERY_RELIABILITY_{name}_PROVIDER"
            ))
            .unwrap_or_else(|_| DEFAULT_HOSTED_PROVIDER.into()),
        };
        validate_stage_settings(&settings)?;
        Ok(settings)
    }

    pub fn hosted_settings(
        &self,
        stage: DiscoveryGenerationStage,
    ) -> DiscoveryStageSettings {
        match stage {
            DiscoveryGenerationStage::Planning => {
                self.inner.config.planning.clone()
            }
            DiscoveryGenerationStage::Selection => {
                self.inner.config.selection.clone()
            }
        }
    }

    /// Snapshot the configured hosted stages without exposing credentials or state paths.
    pub fn effective_models(
        &self,
    ) -> crate::api::types::discovery_settings::DiscoveryEffectiveModels {
        use crate::api::types::discovery_settings::{
            DiscoveryEffectiveModels, DiscoveryModelOverride,
        };
        let stage = |value: &DiscoveryStageSettings| DiscoveryModelOverride {
            model: value.model.clone(),
            provider: value.provider.clone(),
        };
        DiscoveryEffectiveModels {
            planning: stage(&self.inner.config.planning),
            selection: stage(&self.inner.config.selection),
            research: stage(&self.inner.config.research),
        }
    }

    /// Fork only immutable routing configuration. Existing operations keep their old Arc;
    /// budget, transport, concurrency, research locks/cache and stop token remain shared.
    pub fn with_model_override(
        &self,
        value: Option<
            &crate::api::types::discovery_settings::DiscoveryModelOverride,
        >,
    ) -> IntelligenceProviderResult<Self> {
        if let Some(value) = value {
            value.validate().map_err(invalid)?;
        }
        let mut inner = (*self.inner).clone();
        for (name, stage) in [
            ("PLANNING", &mut inner.config.planning),
            ("SELECTION", &mut inner.config.selection),
            ("RESEARCH", &mut inner.config.research),
        ] {
            *stage = match value {
                Some(value) => DiscoveryStageSettings {
                    model: value.model.clone(),
                    provider: value.provider.clone(),
                },
                None => Self::configured_stage(name)?,
            };
            validate_stage_settings(stage)?;
        }
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// Read-only capability/pricing lookup. No reservation, inference or paid probe.
    pub async fn validate_hosted_configuration(
        &self,
    ) -> IntelligenceProviderResult<()> {
        let mut checked = std::collections::HashSet::new();
        for stage in [
            &self.inner.config.planning,
            &self.inner.config.selection,
            &self.inner.config.research,
        ] {
            if checked.insert((&stage.model, &stage.provider)) {
                self.inner
                    .quote(&stage.model, &stage.provider, true)
                    .await?;
            }
        }
        Ok(())
    }

    pub fn budget_snapshot(
        &self,
    ) -> IntelligenceProviderResult<DiscoveryBudgetSnapshot> {
        self.inner.budget.snapshot()
    }
}

fn env_bool(key: &str, default: bool) -> IntelligenceProviderResult<bool> {
    match env::var(key) {
        Ok(value) => match value.as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(invalid("invalid discovery routing policy")),
        },
        Err(env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(invalid("invalid discovery provider environment")),
    }
}

fn env_number<T: std::str::FromStr>(
    key: &str,
    default: T,
) -> IntelligenceProviderResult<T> {
    match env::var(key) {
        Ok(value) => value
            .parse()
            .map_err(|_| invalid("invalid bounded discovery provider setting")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(_) => Err(invalid("invalid discovery provider environment")),
    }
}

fn validate_stage_settings(
    settings: &DiscoveryStageSettings,
) -> IntelligenceProviderResult<()> {
    if settings.model.starts_with(ASTRA_MODEL)
        || settings.model.trim().is_empty()
        || settings.model.len() > 256
        || !settings.model.contains('/')
        || settings.model.chars().any(char::is_whitespace)
        || settings.provider.trim().is_empty()
        || settings.provider.len() > 128
    {
        return Err(invalid(
            "unsupported discovery model or unbounded stage settings",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> IntelligenceProviderError {
    IntelligenceProviderError::InvalidRequest {
        message: message.into(),
    }
}
fn malformed(message: &str) -> IntelligenceProviderError {
    IntelligenceProviderError::MalformedOutput {
        message: message.into(),
    }
}
fn not_configured(message: &str) -> IntelligenceProviderError {
    IntelligenceProviderError::NotConfigured {
        message: message.into(),
    }
}

fn json_bytes(
    value: &Value,
    limit: usize,
) -> IntelligenceProviderResult<Vec<u8>> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| invalid("invalid discovery request envelope"))?;
    if bytes.len() > limit {
        return Err(invalid(
            "discovery request exceeds its bounded context envelope",
        ));
    }
    Ok(bytes)
}
