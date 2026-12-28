//! Operator opt-ins independent of account settings.

section! {
    "experimental", "Experimental", "Features still being tested. Each one stays off until you turn it on.";

    STORY: bool = "experimental.story" {
        "Story (Experimental)",
        "Offers captioned replay and Find my place. Viewers can opt into personal history for reminders, recovery points and saved edits. Turning this off blocks access and recording without deleting their data.",
        Kind::Switch,
        Fallback::Switch(false),
        applies: Applies::AtOnce,
    }
}

#[cfg(test)]
mod tests {
    use crate::{catalog::Applies, settings::Settings};

    use super::STORY;

    #[test]
    fn story_requires_an_explicit_server_opt_in() {
        assert!(!Settings::default().get(&STORY));
        let definition = STORY.setting();
        assert!(definition.title.contains("Experimental"));
        assert_eq!(definition.applies, Applies::AtOnce);
    }
}
