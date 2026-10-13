//! Fence unsupported stored execution contracts without rewriting history.
//!
//! Callers must establish ownership and current authority before applying these
//! guards. A missing setting cannot be supplied from today's defaults: doing so
//! would change both execution meaning and historical canonical revisions.
use crate::error::{MediaError, Result};
use serde_json::Value;

pub(in crate::database::repositories) fn require_pipeline(
    payload: &Value,
) -> Result<()> {
    if payload.get("pipeline").is_none_or(Value::is_null) {
        return Err(MediaError::DiscoveryRetired(
            "Stored discovery settings are no longer supported; start a new discovery request with explicit pipeline settings".into(),
        ));
    }
    Ok(())
}

pub(in crate::database::repositories) fn require_proposal_pipeline(
    payload: &Value,
) -> Result<()> {
    require_pipeline(&payload["request"])
}

pub(in crate::database::repositories) fn require_context_pipelines(
    refinement: Option<&Value>,
    comparison: Option<&Value>,
) -> Result<()> {
    if let Some(refinement) = refinement {
        require_pipeline(&refinement["rule"])?;
        if refinement.get("kind").is_some() {
            serde_json::from_value::<crate::application::discovery_plan_edit::DiscoveryStoredRefinementContext>(refinement.clone())?;
        }
    }
    if let Some(comparison) = comparison {
        require_pipeline(&comparison["rule"])?;
        require_proposal_pipeline(&comparison["base_proposal"])?;
        if let Some(retained) = comparison
            .get("retained_order")
            .filter(|value| !value.is_null())
        {
            require_pipeline(&retained["rule"])?;
        }
    }
    Ok(())
}
