//! Hot publication changes future admissions only. In-flight runs retain their provider Arc.
use super::semantic_discovery::pipeline::DiscoveryPipelineProvider;
use super::*;
use crate::api::types::discovery_settings::{
    DiscoveryEffectiveModels, DiscoveryModelOverride,
};
use crate::infra::intelligence::DiscoveryReliabilityProvider;

pub struct PreparedDiscoveryModelSettings {
    provider: Arc<dyn DiscoveryPipelineProvider>,
}
impl fmt::Debug for PreparedDiscoveryModelSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedDiscoveryModelSettings")
            .finish_non_exhaustive()
    }
}
impl PreparedDiscoveryModelSettings {
    pub async fn validate(&self) -> IntelligenceProviderResult<()> {
        self.provider.validate_hosted_configuration().await
    }
    pub fn effective(
        &self,
    ) -> IntelligenceProviderResult<DiscoveryEffectiveModels> {
        self.provider.effective_models().ok_or_else(|| {
            IntelligenceProviderError::NotConfigured {
                message: "Discovery hosted settings are unavailable".into(),
            }
        })
    }
}
impl IntelligenceRunManager {
    pub(super) fn current_discovery_settings_provider(
        &self,
    ) -> IntelligenceProviderResult<Arc<dyn DiscoveryPipelineProvider>> {
        let mut cache = self.reliability_provider.lock().map_err(|_| {
            IntelligenceProviderError::InvalidRequest {
                message: "Discovery provider settings are unavailable".into(),
            }
        })?;
        if cache.is_none() {
            *cache = if crate::infra::intelligence::QwenDiscovery::configured()
            {
                Some(Arc::new(
                    crate::infra::intelligence::QwenDiscovery::from_env()?,
                ))
            } else {
                DiscoveryReliabilityProvider::from_env()?
                    .map(|p| Arc::new(p) as Arc<dyn DiscoveryPipelineProvider>)
            };
        }
        cache
            .clone()
            .ok_or_else(|| IntelligenceProviderError::NotConfigured {
                message: "Hosted Discovery is disabled or is not configured"
                    .into(),
            })
    }
    pub fn discovery_effective_models(
        &self,
    ) -> IntelligenceProviderResult<DiscoveryEffectiveModels> {
        if let Some(effective) = self
            .reliability_provider
            .lock()
            .ok()
            .and_then(|p| p.as_ref().and_then(|p| p.effective_models()))
        {
            return Ok(effective);
        }
        Self::discovery_environment_models()
    }
    pub fn discovery_environment_models()
    -> IntelligenceProviderResult<DiscoveryEffectiveModels> {
        let stage = |name| {
            DiscoveryReliabilityProvider::configured_stage(name).map(|s| {
                DiscoveryModelOverride {
                    model: s.model,
                    provider: s.provider,
                }
            })
        };
        Ok(DiscoveryEffectiveModels {
            planning: stage("PLANNING")?,
            selection: stage("SELECTION")?,
            research: stage("RESEARCH")?,
        })
    }
    pub fn prepare_discovery_model_settings(
        &self,
        value: Option<&DiscoveryModelOverride>,
    ) -> IntelligenceProviderResult<PreparedDiscoveryModelSettings> {
        Ok(PreparedDiscoveryModelSettings {
            provider: self
                .current_discovery_settings_provider()?
                .with_model_override(value)?,
        })
    }
    /// Publication is infallible after durable commit and retains every manager owner.
    pub fn apply_discovery_model_settings(
        &self,
        prepared: PreparedDiscoveryModelSettings,
    ) {
        let mut cache =
            self.reliability_provider.lock().unwrap_or_else(|poison| {
                self.reliability_provider.clear_poison();
                poison.into_inner()
            });
        *cache = Some(prepared.provider);
    }
}
