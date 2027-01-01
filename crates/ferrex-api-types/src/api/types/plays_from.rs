//! Who plays a title (`GET /api/v1/media/{id}/from`).
use serde::{Deserialize, Serialize};

/// What the page of a title says about the sources that play it. The words are
/// the same in every app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaysFrom {
    /// For example `From North TV`. There are none for a title that this
    /// server plays from its own files.
    pub words: Option<String>,
    /// Nothing comes from there right now. The words say so.
    #[serde(default)]
    pub is_away: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_of_this_server_needs_no_words() {
        let own = r#"{"words":null,"is_away":false}"#;
        let none = PlaysFrom::default();
        assert_eq!(serde_json::to_string(&none).unwrap(), own);
        assert_eq!(serde_json::from_str::<PlaysFrom>("{}").unwrap(), none);
        let away = PlaysFrom {
            words: Some("North TV does not answer".into()),
            is_away: true,
        };
        let wire = r#"{"words":"North TV does not answer","is_away":true}"#;
        assert_eq!(serde_json::to_string(&away).unwrap(), wire);
        assert_eq!(serde_json::from_str::<PlaysFrom>(wire).unwrap(), away);
    }
}
