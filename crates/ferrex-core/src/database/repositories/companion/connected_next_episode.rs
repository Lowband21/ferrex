//! Strict successor of the actual current ordinary episode. Global Continue
//! Watch status may choose an earlier item and is not this playback contract.
use super::*;
use crate::domain::companion::connected::NextEpisodeSelection;
use ferrex_model::{EpisodeID, MediaID, channels::CanonicalMediaKey};
impl PostgresCompanionRepository {
    pub fn with_connected_next_episode(mut self) -> Self {
        self.connected_next_episode = true;
        self.connected_ordinary_replacements = true;
        self
    }
    pub(super) async fn capture_connected_next_episode(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        snapshot: &ReceiverSnapshot,
    ) -> Result<NextEpisodeSelection> {
        let Some(PlaybackContext::Ordinary { binding }) = &snapshot.context
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        if !matches!(binding.media_id, MediaID::Episode(_)) {
            return Err(CompanionError::Conflict("unsupported_context"));
        }
        let (_, source) = ledger::resolve_on(tx, corpus, binding.media_id)
            .await
            .map_err(domain_error)?;
        if source != binding.canonical_media_key {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let CanonicalMediaKey::Episode {
            provider,
            series_id,
            season_number,
            episode_number,
        } = source
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        let ids: Vec<Uuid> = corpus.library_ids().iter().map(|l| l.0).collect();
        let next: Option<(Uuid, i16, i16)> = sqlx::query_file!(
            "src/database/repositories/companion/next_episode.sql",
            series_id as i64,
            season_number as i16,
            episode_number as i16,
            &ids,
            corpus.account_id(),
            binding.media_id.as_uuid(),
            provider == ferrex_model::channels::CanonicalProvider::Local
        )
        .fetch_optional(&mut **tx)
        .await?
        .map(|r| (r.id, r.season_number, r.episode_number));
        let (id, season, episode) =
            next.ok_or(CompanionError::Conflict("next_episode_unavailable"))?;
        let media = MediaID::Episode(EpisodeID(id));
        let (_, key) = ledger::resolve_on(tx, corpus, media)
            .await
            .map_err(domain_error)?;
        if key
            != (CanonicalMediaKey::Episode {
                provider,
                series_id,
                season_number: u16::try_from(season)
                    .map_err(|_| CompanionError::Conflict("context_changed"))?,
                episode_number: u16::try_from(episode)
                    .map_err(|_| CompanionError::Conflict("context_changed"))?,
            })
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        Ok(NextEpisodeSelection {
            source_episode: binding.media_id,
            source_key: source,
            target: StartTarget::OrdinaryMedia {
                media_id: media,
                intent:
                    crate::domain::watch::OrdinaryViewingStartIntent::Resume,
            },
            target_key: key,
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
        })
    }
    pub(super) async fn verify_connected_next_episode(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        snapshot: &ReceiverSnapshot,
        operation: &ConnectedOperation,
    ) -> Result<()> {
        if operation.request().action != Action::NextEpisode {
            return Ok(());
        }
        let saved = operation.next_episode().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?;
        let current =
            Self::capture_connected_next_episode(tx, corpus, snapshot).await?;
        if saved != &current {
            return Err(CompanionError::Conflict("next_episode_changed"));
        }
        Ok(())
    }
}
