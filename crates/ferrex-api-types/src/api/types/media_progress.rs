//! Watch progress of one media item (`GET /api/v1/media/{id}/progress`).
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Progress of one logical media item, the `data` of an `ApiResponse` whose
/// absence means the item has neither progress nor a completion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaProgressResponse {
    pub media_id: Uuid,
    /// Seconds; 0 for an item that is completed without stored progress.
    pub position: f32,
    /// Seconds; 0 for an item that is completed without stored progress.
    pub duration: f32,
    /// `position / duration * 100`, or 100 for a completed item without
    /// stored progress.
    pub percentage: f32,
    pub is_completed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_progress_keeps_the_handler_bytes() {
        let progress = MediaProgressResponse {
            media_id: Uuid::from_u128(
                0x0123_4567_89ab_cdef_0123_4567_89ab_cdef,
            ),
            position: 1800.0,
            duration: 7200.0,
            percentage: 25.0,
            is_completed: false,
        };
        let wire = r#"{"media_id":"01234567-89ab-cdef-0123-456789abcdef","position":1800.0,"duration":7200.0,"percentage":25.0,"is_completed":false}"#;
        assert_eq!(serde_json::to_string(&progress).unwrap(), wire);
        assert_eq!(
            serde_json::from_str::<MediaProgressResponse>(wire).unwrap(),
            progress
        );
    }
}
