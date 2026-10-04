//! Intelligence provider adapters.

mod openai_compatible;

pub use openai_compatible::{
    OpenAiCompatibleProvider, OpenAiCompatibleProviderConfig,
    is_local_discovery_endpoint,
};
