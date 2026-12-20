//! Optional, read-only channel tools. A client which only supports the
//! original guide remains usable when the extra routes aren't advertised.
use super::*;
use ferrex_api_types::types::SeriesID;

/// Independently negotiated optional features for a channel guide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelExtras {
    /// Read the server state for visible Home placements.
    pub summaries: bool,
    /// Occurrence history, without playback authorization.
    pub activity: bool,
    /// The server can evaluate independent series episode limits.
    pub episodes: bool,
    /// A supported preset for independent progress and repeat.
    pub reruns: bool,
}

/// History has no detail or playback directive. A redaction carries
/// neither media identity nor display title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelEvent {
    /// Event identity. A title may occur multiple times.
    pub id: String,
    /// Server timestamp in Unix milliseconds.
    pub recorded_ms: i64,
    /// Whether playback was skipped.
    pub skipped: bool,
    /// Authorized item for display context only.
    pub item: Option<ContentId>,
    /// Server-provided display title, absent for unavailable items.
    pub title: Option<String>,
}

/// Bounded, in newest-first server order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelHistory {
    /// Factual events in this page.
    pub events: Vec<ChannelEvent>,
    /// Opaque continuation for this exact request.
    pub cursor: Option<String>,
}

/// A whole season (neither endpoint) or an inclusive episode interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelEpisodeRange {
    /// Zero is allowed for specials.
    pub season: u16,
    /// First episode, when bounded.
    pub first: Option<u16>,
    /// Last episode, when bounded.
    pub last: Option<u16>,
}

/// A server-qualified series and the effective episode selection for it.
/// Channel collections may have multiple sources for a single canonical key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelSeriesChoice {
    /// Stable, opaque identity for the editor.
    pub key: String,
    /// Local series UUID from the authorized corpus.
    pub series: Option<String>,
    /// Unavailable series have no display context.
    pub title: Option<String>,
    /// Revision of the saved choice, before any unsaved edits.
    pub revision: u64,
    /// Only current independent members can be edited.
    pub editable: bool,
    /// None means all episodes. An empty list skips the series.
    pub ranges: Option<Vec<ChannelEpisodeRange>>,
}

/// A series edit inside a personal preview. No independent write endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelEpisodeEdit {
    /// Opaque canonical key from the last preview.
    pub key: String,
    /// Qualified local series locator.
    pub series: String,
    /// Revision before the draft.
    pub revision: u64,
    /// None means include all, an empty list excludes the series.
    pub ranges: Option<Vec<ChannelEpisodeRange>>,
}

/// Read-only schedule page. Definition changes invalidate the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelEpisodePage {
    /// Saved choices in server order.
    pub series: Vec<ChannelSeriesChoice>,
    /// Opaque continuation.
    pub cursor: Option<String>,
}

fn valid_cursor(cursor: Option<&str>) -> bool {
    cursor.is_none_or(|value| {
        present(value, 8192) && !value.chars().any(char::is_control)
    })
}

impl ChannelClient {
    /// Read the optional extension independently of the base capability.
    pub fn extra_capabilities(&self) -> Result<FeatureRequest, Error> {
        let support = self.support();
        if !support.personal || !support.collections {
            return Err(Error::Unsupported);
        }
        Ok(FeatureRequest::new(
            FeatureMethod::Get,
            routes::STANDARD_DESKTOP_CAPABILITIES,
            MAX_BYTES,
        )
        .parameter("version", STANDARD_DESKTOP_CHANNELS_VERSION))
    }

    /// Add capabilities to a new client under the same verified grant.
    pub fn with_extras(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, Refusal> {
        self.extra_capabilities().map_err(|_| Refusal::Malformed)?;
        let mut raw =
            response::decode_json(status, retry_after, body, MAX_BYTES)?
                .ok_or(Refusal::Malformed)?;
        if raw["version"].as_u64() != Some(1) {
            return Err(Refusal::Malformed);
        }
        // Unknown future presets are inert; do not erase independent options.
        raw["presets"]
            .as_array_mut()
            .ok_or(Refusal::Malformed)?
            .retain(|p| {
                matches!(
                    p["preset"].as_str(),
                    Some("following" | "favorite_reruns")
                )
            });
        let descriptor: StandardDesktopChannelsCapabilityV1 =
            serde_json::from_value(raw).map_err(|_| Refusal::Malformed)?;
        let options = self.editor_options();
        let mut reruns = descriptor
            .presets
            .iter()
            .filter(|p| p.preset == ChannelPresetV1::FavoriteReruns);
        let enabled = reruns.next().is_some_and(|p| {
            let source = &p.source_defaults;
            p.source_order == SourceOrder::ShuffledRounds
                && p.turn_length == TurnLength::OneItem
                && source.progress_policy == ChannelProgressPolicy::Independent
                && source.independent_start == Some(IndependentStart::Beginning)
                && source.caught_up == CaughtUpBehavior::Repeat
                && source.collection_processing
                    == CollectionProcessing::AfterTurn
                && options.one_item
                && options.shuffled
                && options.repeat
                && options.rotations.contains(&ScheduleRotation::Turn)
        }) && reruns.next().is_none();
        Ok(Self {
            extras: ChannelExtras {
                summaries: descriptor.home_summaries_version
                    == Some(HOME_CHANNEL_SUMMARIES_VERSION),
                activity: descriptor.recent_activity_version
                    == Some(CHANNEL_ACTIVITY_VERSION),
                episodes: descriptor.independent_selection_version
                    == Some(INDEPENDENT_SELECTION_VERSION),
                reruns: enabled,
            },
            ..self.clone()
        })
    }

    /// Optional guide controls. All are off until negotiation succeeds.
    pub fn extras(&self) -> ChannelExtras {
        self.extras
    }

    fn page(
        &self,
        route: &str,
        channel: &str,
        cursor: Option<&str>,
    ) -> Result<FeatureRequest, Error> {
        id(channel)?;
        if !valid_cursor(cursor) {
            return Err(Error::Invalid);
        }
        let mut request = self.negotiate(
            FeatureRequest::new(
                FeatureMethod::Get,
                route.replace("{id}", channel),
                MAX_BYTES,
            )
            .parameter("version", 1)
            .parameter("limit", 20),
        );
        if let Some(cursor) = cursor {
            request = request.parameter("cursor", cursor);
        }
        Ok(request)
    }

    /// History for this channel, scoped to the authorized owner.
    pub fn activity(
        &self,
        channel: &str,
        cursor: Option<&str>,
    ) -> Result<FeatureRequest, Error> {
        if !self.extras.activity {
            return Err(Error::Unsupported);
        }
        self.page(routes::ACTIVITY, channel, cursor)
    }

    /// Discard uncorrelated occurrences and invalid pages as a unit.
    pub fn decode_activity(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelHistory, Refusal> {
        self.activity(channel, None)
            .map_err(|_| Refusal::Malformed)?;
        let page: ChannelActivityPageV1 =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if page.version != CHANNEL_ACTIVITY_VERSION
            || page.channel_id.to_string() != channel
            || page.items.len() > 20
            || !valid_cursor(page.next_cursor.as_deref())
        {
            return Err(Refusal::Malformed);
        }
        let mut seen = HashSet::new();
        let mut events = Vec::with_capacity(page.items.len());
        for event in page.items {
            if event.event_id.is_nil()
                || !seen.insert(event.event_id)
                || event.recorded_at_ms <= 0
                || event.occurrence_id.is_nil()
                || [event.viewing_id, event.turn_id, event.source_id]
                    .into_iter()
                    .flatten()
                    .any(|id| id.is_nil())
            {
                return Err(Refusal::Malformed);
            }
            let (item, title) = if let Some(row) = event.item {
                if !playable(row.media_id)
                    || !present(&row.title, 4096)
                    || row
                        .occurrence_id
                        .is_some_and(|id| id != event.occurrence_id)
                    || row.turn_id.is_some_and(|id| Some(id) != event.turn_id)
                    || row
                        .source_id
                        .is_some_and(|id| Some(id) != event.source_id)
                    || row.canonical_media_key.is_some_and(|key| {
                        !key.is_valid()
                            || !matches!(
                                (row.media_id, key),
                                (
                                    MediaID::Movie(_),
                                    CanonicalMediaKey::Movie { .. }
                                ) | (
                                    MediaID::Episode(_),
                                    CanonicalMediaKey::Episode { .. }
                                )
                            )
                    })
                {
                    return Err(Refusal::Malformed);
                }
                (Some(row.media_id.into()), Some(row.title))
            } else {
                (None, None)
            };
            events.push(ChannelEvent {
                id: event.event_id.to_string(),
                recorded_ms: event.recorded_at_ms,
                skipped: event.kind == ChannelActivityKindV1::Skipped,
                item,
                title,
            });
        }
        Ok(ChannelHistory {
            events,
            cursor: page.next_cursor,
        })
    }

    /// Read saved season and episode choices without creating an edit.
    pub fn saved_episodes(
        &self,
        channel: &str,
        cursor: Option<&str>,
    ) -> Result<FeatureRequest, Error> {
        if !self.extras.episodes {
            return Err(Error::Unsupported);
        }
        self.page(routes::INDEPENDENT_SELECTIONS, channel, cursor)
    }

    /// A schedule from another definition is never shown alongside this one.
    pub fn decode_saved_episodes(
        &self,
        base: &ChannelBase,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelEpisodePage, Refusal> {
        self.saved_episodes(&base.id, None)
            .map_err(|_| Refusal::Malformed)?;
        let page: IndependentSelectionsV1 =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if base.kind != ChannelKind::Personal
            || base.revision == 0
            || page.version != INDEPENDENT_SELECTION_VERSION
            || page.channel_id.to_string() != base.id
            || page.definition_revision != base.revision
            || page.items.len() > 20
            || !valid_cursor(page.next_cursor.as_deref())
        {
            return Err(Refusal::Malformed);
        }
        Ok(ChannelEpisodePage {
            series: self.series_choices(page.items, &[])?,
            cursor: page.next_cursor,
        })
    }

    pub(super) fn series_choices(
        &self,
        rows: Vec<QualifiedIndependentSelectionV1>,
        edits: &[ChannelEpisodeEdit],
    ) -> Result<Vec<ChannelSeriesChoice>, Refusal> {
        if !self.extras.episodes {
            return Err(Refusal::Malformed);
        }
        let mut keys = HashSet::new();
        let mut ids = HashSet::new();
        let mut choices = Vec::with_capacity(rows.len());
        for row in rows {
            if !row.canonical_series_key.is_valid()
                || !keys.insert(row.canonical_series_key)
                || row.content_revision != self.grant.corpus_revision
                || row.policy_revision != self.grant.policy_revision
            {
                return Err(Refusal::Malformed);
            }
            let series = match (row.series_id, row.title.as_deref()) {
                (None, None) if !row.editable => None,
                (Some(MediaID::Series(id)), Some(title))
                    if !id.0.is_nil()
                        && ids.insert(id.0)
                        && present(title, 4096) =>
                {
                    Some(id.0.to_string())
                }
                _ => return Err(Refusal::Malformed),
            };
            let ranges = match row.selection {
                IndependentSeriesSelectionV1::All => None,
                IndependentSeriesSelectionV1::Only { windows } => {
                    if windows.len() > SELECTION_MAX_WINDOWS {
                        return Err(Refusal::Malformed);
                    }
                    let ranges = windows
                        .into_iter()
                        .map(|window| ChannelEpisodeRange {
                            season: window.season_number,
                            first: window.first_episode,
                            last: window.last_episode,
                        })
                        .collect::<Vec<_>>();
                    if normalized_ranges(&ranges).as_ref() != Some(&ranges) {
                        return Err(Refusal::Malformed);
                    }
                    Some(ranges)
                }
            };
            choices.push(ChannelSeriesChoice {
                key: row.canonical_series_key.storage_key(),
                ranges: if series.is_some() { ranges } else { None },
                series,
                title: row.title,
                revision: row.selection_revision,
                editable: row.editable,
            });
        }
        for edit in edits {
            let Some(row) =
                choices.iter().find(|r| r.key == edit.key && r.editable)
            else {
                return Err(Refusal::Malformed);
            };
            if row.revision != edit.revision || row.ranges != edit.ranges {
                return Err(Refusal::Malformed);
            }
        }
        Ok(choices)
    }
}

impl ChannelEpisodeEdit {
    pub(super) fn wire(&self) -> Result<IndependentSelectionEditV1, Error> {
        let selection = if let Some(ranges) = &self.ranges {
            if ranges.len() > SELECTION_MAX_WINDOWS
                || normalized_ranges(ranges).as_ref() != Some(ranges)
            {
                return Err(Error::Invalid);
            }
            let windows = ranges
                .iter()
                .map(|w| SeriesEpisodeWindowV1 {
                    season_number: w.season,
                    first_episode: w.first,
                    last_episode: w.last,
                })
                .collect();
            IndependentSeriesSelectionV1::Only { windows }
        } else {
            IndependentSeriesSelectionV1::All
        };
        Ok(IndependentSelectionEditV1 {
            series_id: MediaID::Series(SeriesID(id(&self.series)?)),
            expected_selection_revision: self.revision,
            selection,
        })
    }
}

/// The editor shows the same deterministic union that the server saves.
/// Keep "only these ranges" separate from the all-episodes switch.
pub fn normalized_ranges(
    ranges: &[ChannelEpisodeRange],
) -> Option<Vec<ChannelEpisodeRange>> {
    if ranges.len() > SELECTION_MAX_WINDOWS + 1 {
        return None;
    }
    let mut ordered = ranges.to_vec();
    ordered.sort_unstable_by_key(|row| (row.season, row.first, row.last));
    let mut result: Vec<ChannelEpisodeRange> =
        Vec::with_capacity(ordered.len());
    for row in ordered {
        match (row.first, row.last) {
            (Some(a), Some(b)) if a <= b => {}
            (None, None) => {}
            _ => return None,
        }
        if let Some(prev) = result.last_mut().filter(|p| p.season == row.season)
        {
            match (prev.last, row.first, row.last) {
                (None, _, _) => continue,
                (Some(end), Some(a), Some(b)) if a <= end.saturating_add(1) => {
                    prev.last = Some(end.max(b));
                    continue;
                }
                _ => {}
            }
        }
        result.push(row);
    }
    (result.len() <= SELECTION_MAX_WINDOWS).then_some(result)
}
