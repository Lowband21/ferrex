//! Trailers of a film or a series (`GET /api/v1/media/{id}/trailers`).
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A trailer that lies beside a film or a series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trailer {
    /// Its file. That is played like the one of a film, but it has no title of
    /// its own, so nobody's progress is kept.
    pub id: Uuid,
    /// What to call it, such as `Trailer`, or `Trailer 2` beside others.
    pub name: String,
    /// How long it is, once the server has looked into it.
    pub seconds: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailer_can_be_told_before_anybody_knows_its_length() {
        let trailer = Trailer {
            id: Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef),
            name: "Trailer 2".into(),
            seconds: None,
        };
        let wire = r#"{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"Trailer 2","seconds":null}"#;
        assert_eq!(serde_json::to_string(&trailer).unwrap(), wire);
        assert_eq!(serde_json::from_str::<Trailer>(wire).unwrap(), trailer);
        let short = r#"{"id":"01234567-89ab-cdef-0123-456789abcdef","name":"Trailer 2"}"#;
        assert_eq!(serde_json::from_str::<Trailer>(short).unwrap(), trailer);
    }
}
