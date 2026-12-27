//! Shared by the repository and connected-command skip tests.
use super::{
    ChannelNegotiation, PersonalChannelDraft, PersonalChannelPreviewRequest,
    PostgresChannelRepository, UpdateChannelRequest,
};
use uuid::Uuid;

/// Keep the issued turn playable but leave nothing to select on the next skip.
/// Omitting a definition revision alone does not empty the server's schedule.
pub(super) async fn clear_future_sources(
    repo: &PostgresChannelRepository,
    owner: Uuid,
    channel: Uuid,
    negotiation: ChannelNegotiation,
) -> anyhow::Result<()> {
    let def = repo.personal_get(owner, channel, negotiation).await?;
    let preview = repo
        .personal_preview(
            owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(channel),
                expected_definition_revision: Some(def.revision),
                draft: PersonalChannelDraft {
                    title: def.title,
                    source_order: def.source_order,
                    turn_length: def.turn_length,
                    sources: vec![],
                },
            },
            negotiation,
        )
        .await?;
    repo.update_personal(
        owner,
        channel,
        UpdateChannelRequest {
            preview_id: preview.preview_id,
            command_id: Uuid::now_v7(),
            expected_revision: def.revision,
        },
        negotiation,
    )
    .await?;
    Ok(())
}
