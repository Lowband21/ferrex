//! Intelligence provider adapters.

mod discovery_budget;
mod discovery_provider;
mod openai_compatible;

pub use discovery_budget::{
    DISCOVERY_EXPERIMENT_LIMIT_MICROUSD, DiscoveryBudgetSnapshot,
    SharedDiscoveryBudget,
};
pub use discovery_provider::*;

pub use openai_compatible::{
    OpenAiCompatibleProvider, OpenAiCompatibleProviderConfig,
    is_local_discovery_endpoint,
};

pub(crate) use openai_compatible::bounded_chat_request_bytes;
