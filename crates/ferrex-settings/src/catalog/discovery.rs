//! Finding titles by description, with a language model.

use super::Rule;

section! {
    "discovery", "Discovery", "Finds titles by description and builds collections, with a language model that you choose.";

    ENABLED: bool = "discovery.enabled" {
        "Search by description",
        "Uses the model provider below for every search.",
        Kind::Switch,
        Fallback::Switch(false),
        older: [OlderName::Same("FERREX_DISCOVERY_ENABLED")],
    }
    API_KEY: Option<String> = "discovery.key" {
        "Provider key",
        "The key of the model provider. Searches are charged to it.",
        Kind::Secret { min: 8 },
        Fallback::Text(""),
        older: [OlderName::Same("FERREX_DISCOVERY_API_KEY")],
    }
    MODEL: Option<String> = "discovery.model" {
        "Model for searches",
        "The provider's name for the model. Leave it empty for the one Ferrex suggests.",
        Kind::Text { optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        level: Level::Advanced,
    }
    PROVIDER: Option<String> = "discovery.provider" {
        "Who runs the model",
        "The provider's name for the company that answers. It belongs to the model above.",
        Kind::Text { optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        level: Level::Advanced,
    }
    LOCAL: bool = "discovery.local.enabled" {
        "Use your own model",
        "Runs questions about your library on a model server of your own.",
        Kind::Switch,
        Fallback::Switch(false),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_ENABLED")],
    }
    LOCAL_ADDRESS: Option<String> = "discovery.local.address" {
        "Model server",
        "The address of a server that understands the OpenAI interface.",
        Kind::Url { https: false },
        Fallback::Text("http://localhost:8081/v1"),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_BASE_URL")],
    }
    LOCAL_KEY: Option<String> = "discovery.local.key" {
        "Model server key",
        "Only if your model server asks for one.",
        Kind::Secret { min: 1 },
        Fallback::Text(""),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_API_KEY")],
    }
    LOCAL_MODEL: Option<String> = "discovery.local.model" {
        "Model",
        "The name your model server knows it by.",
        Kind::Text { optional: true },
        Fallback::Text("gemma-4-12b"),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MODEL")],
    }
    ANSWER_TIME: Duration = "discovery.local.answer_time" {
        "Longest wait for an answer",
        "Large models on small machines need more.",
        Kind::Time { min: 1_000, max: 3_600_000 },
        Fallback::Text("1m"),
        level: Level::Advanced,
        older: [OlderName::Millis("FERREX_INTELLIGENCE_MODEL_TIMEOUT_MS")],
    }
    LOOKUP_TIME: Duration = "discovery.local.lookup_time" {
        "Longest wait for a lookup",
        "Lookups in your library that the model asks for.",
        Kind::Time { min: 1_000, max: 3_600_000 },
        Fallback::Text("20s"),
        level: Level::Advanced,
        older: [OlderName::Millis("FERREX_INTELLIGENCE_TOOL_TIMEOUT_MS")],
    }
    TOTAL_TIME: Duration = "discovery.local.total_time" {
        "Longest time for a question",
        "All answers and lookups together.",
        Kind::Time { min: 1_000, max: 7_200_000 },
        Fallback::Text("3m"),
        level: Level::Advanced,
        older: [OlderName::Millis("FERREX_INTELLIGENCE_TOTAL_TIMEOUT_MS")],
    }
    STEPS: u32 = "discovery.local.steps" {
        "Steps per question",
        "How often the model may think again.",
        Kind::Number { min: 1, max: 200, unit: "steps", automatic: false },
        Fallback::Number(12),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MAX_STEPS")],
    }
    LOOKUPS: u32 = "discovery.local.lookups" {
        "Lookups per question",
        "How often the model may look something up.",
        Kind::Number { min: 1, max: 500, unit: "lookups", automatic: false },
        Fallback::Number(24),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MAX_TOOL_CALLS")],
    }
    ANSWER_BYTES: usize = "discovery.local.answer_bytes" {
        "Longest answer",
        "In bytes.",
        Kind::Number { min: 1_024, max: 16_777_216, unit: "bytes", automatic: false },
        Fallback::Number(65_536),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MAX_OUTPUT_BYTES")],
    }
    LOOKUP_BYTES: usize = "discovery.local.lookup_bytes" {
        "Longest lookup result",
        "In bytes.",
        Kind::Number { min: 1_024, max: 67_108_864, unit: "bytes", automatic: false },
        Fallback::Number(262_144),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MAX_TOOL_RESULT_BYTES")],
    }
    RETRIES: u32 = "discovery.local.retries" {
        "Tries after a failure",
        "Only for failures that may pass.",
        Kind::Number { min: 0, max: 10, unit: "tries", automatic: false },
        Fallback::Number(1),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_MAX_RETRIES")],
    }
    QUESTIONS_PER_PERSON: u32 = "discovery.local.per_person" {
        "Questions per person at once",
        "Further questions wait until one is answered.",
        Kind::Number { min: 1, max: 16, unit: "questions", automatic: false },
        Fallback::Number(1),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_INTELLIGENCE_PER_USER_CONCURRENCY")],
    }
}

pub(super) const RULES: &[Rule] = &[Rule {
    key: "discovery.provider",
    broken: |settings| {
        settings.get(&MODEL).is_some() != settings.get(&PROVIDER).is_some()
    },
    message: "and the model belong together. Set both or neither",
}];
