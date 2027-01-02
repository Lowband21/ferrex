//! Concrete DTO adapter. No source expansion, scheduler or ordinary watch writes.
use super::{
    Effect, ManualAction, Message, ReadRequest, ReadResponse, WritePayload,
    WriteResponse, model::*,
};
use ferrex_core::query::types::SearchField;
use ferrex_core::{api::types::channels as wire, domain::watch};
use ferrex_model::{MediaID, channels::ChannelProgressPolicy};
use ferrex_player_api::{
    channels::{
        PersonalChannelApi, PersonalChannelError, PersonalDelivery,
        PersonalResult, PreparedPersonal,
    },
    services::api::ApiService,
};
use ferrex_player_search::SearchService;
use futures::StreamExt;
use iced::Task;
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Clone)]
enum PreparedWrite {
    Save(PreparedPersonal<wire::ChannelDocument>),
    Manual(PreparedPersonal<watch::WatchCommandResponse>),
    Follow(PreparedPersonal<wire::FollowChannelResponse>),
}
/// The foundation binds one captured API handle before async dispatch. The
/// feature owns preparation; the shared root retains playback/navigation effects.
#[derive(Debug)]
pub struct Io {
    build: Option<PlanningRequest>,
    pub authority: Authority,
    api: PersonalChannelApi,
    service: Arc<dyn ApiService>,
    search: Arc<SearchService>,
    prepared: HashMap<Uuid, PreparedWrite>,
    labels: HashMap<SourceTarget, String>,
}
/// Navigating away, cancelling, or dropping the captured login releases
/// the in-flight inference request. The normal read gate also rejects races.
#[derive(Debug)]
struct PlanningRequest(futures::future::AbortHandle);
impl Drop for PlanningRequest {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Io {
    pub fn new(
        authority: Authority,
        api: PersonalChannelApi,
        service: Arc<dyn ApiService>,
        search: Arc<SearchService>,
    ) -> Self {
        Self {
            authority,
            api,
            service,
            search,
            build: None,
            prepared: HashMap::new(),
            labels: HashMap::new(),
        }
    }
    /// Returns shared-owner effects untouched. No playback command is sent here.
    pub fn dispatch(
        &mut self,
        effect: Effect,
    ) -> Result<Task<Message>, Effect> {
        match effect {
            Effect::Archive {
                authority,
                operation,
                change,
            } => {
                if authority != self.authority {
                    return Ok(Task::none());
                }
                let api = self.api.clone();
                let service = self.service.clone();
                Ok(Task::perform(
                    async move {
                        if api.check_current().is_err() {
                            return false;
                        }
                        let request = wire::ArchiveChannelRequest {
                            expected_revision: change.revision,
                            archived: change.archived,
                        };
                        if change.personal {
                            api.archive_personal(change.id, &request)
                                .await
                                .is_ok()
                        } else {
                            let Ok(answer) = service
                                .archive_channel(change.id, request)
                                .await
                            else {
                                return false;
                            };
                            api.check_current().is_ok()
                                && answer.id == change.id
                                && answer.archived == change.archived
                                && change.revision.checked_add(1)
                                    == Some(answer.revision)
                        }
                    },
                    move |success| {
                        super::guide::send(super::guide::Action::Answer {
                            authority: authority.clone(),
                            operation,
                            success,
                        })
                    },
                ))
            }
            Effect::Read { key, request } => {
                if key.authority != self.authority {
                    return Ok(Task::none());
                }
                let api = self.api.clone();
                let service = self.service.clone();
                let search = self.search.clone();
                let account_id = self.authority.account_id;
                let reply = key.clone();
                let future = read(api, service, search, request, account_id);
                if matches!(key.target, ReadTarget::Build) {
                    let (work, handle) = futures::future::abortable(future);
                    self.build = Some(PlanningRequest(handle));
                    return Ok(Task::perform(
                        work,
                        move |result| match result {
                            Ok(result) => Message::ReadCompleted {
                                key: reply.clone(),
                                result,
                            },
                            Err(_) => Message::Noop,
                        },
                    ));
                }
                Ok(Task::perform(future, move |result| {
                    Message::ReadCompleted {
                        key: reply.clone(),
                        result,
                    }
                }))
            }
            Effect::Write {
                authority,
                command_id,
                payload,
            } => {
                if authority != self.authority {
                    return Ok(Task::none());
                }
                if let WritePayload::Save { draft, .. } = &payload {
                    for source in &draft.sources {
                        self.labels.insert(
                            source.target.clone(),
                            source.title.clone(),
                        );
                    }
                }
                let prepared = self
                    .prepared
                    .get(&command_id)
                    .cloned()
                    .map(Ok)
                    .unwrap_or_else(|| {
                        prepare(&self.api, command_id, &payload)
                    });
                let prepared = match prepared {
                    Ok(prepared) => {
                        self.prepared.insert(command_id, prepared.clone());
                        prepared
                    }
                    Err(error) => {
                        return Ok(Task::done(Message::WriteCompleted {
                            authority,
                            command_id,
                            result: Err(error),
                        }));
                    }
                };
                let api = self.api.clone();
                let labels = self.labels.clone();
                Ok(Task::perform(
                    write(api, command_id, payload, prepared, labels),
                    move |result| Message::WriteCompleted {
                        authority: authority.clone(),
                        command_id,
                        result,
                    },
                ))
            }
            other => Err(other),
        }
    }
    pub fn settled(&mut self, state: &super::PersonalState) {
        if !state.reads.in_flight(&ReadTarget::Build) {
            self.build = None;
        }
        self.prepared.retain(|id, _| {
            state.writes.get(id).is_some_and(|a| a.unresolved())
        });
    }
}
fn protocol(mutation: bool) -> PersonalChannelError {
    PersonalChannelError::protocol(if mutation {
        PersonalDelivery::Uncertain
    } else {
        PersonalDelivery::ReadOnly
    })
}
fn read_error(_: impl std::fmt::Display) -> PersonalChannelError {
    protocol(false)
}

pub fn limits(cap: &wire::PersonalChannelsCapability) -> Option<Limits> {
    if cap.version != 1
        || cap.definition_schema_version != 2
        || cap.session_schema_version != 2
        || !cap.identified_ordinary_viewings
        || !cap
            .progress_policies
            .contains(&ChannelProgressPolicy::Ordinary)
        || !cap
            .progress_policies
            .contains(&ChannelProgressPolicy::Independent)
        || !cap
            .independent_start
            .contains(&wire::IndependentStart::FromOrdinary)
        || !cap
            .independent_start
            .contains(&wire::IndependentStart::Beginning)
        || !cap.turn_lengths.iter().any(|v| v == "one_item")
        || cap.max_sources == 0
        || cap.max_sources > 50
        || cap.max_turn_items == 0
        || cap.max_turn_items > 50
        || cap.max_forecast_items == 0
        || cap.max_forecast_items > 50
        || cap.refresh_after_ms == 0
    {
        return None;
    }
    let processing: Vec<_> = cap
        .collection_processing
        .iter()
        .copied()
        .map(processing)
        .collect();
    let source_orders: Vec<_> =
        cap.source_orders.iter().copied().map(order).collect();
    if processing.is_empty()
        || source_orders.is_empty()
        || !cap.caught_up.contains(&wire::CaughtUpBehavior::Wait)
    {
        return None;
    }
    Some(Limits {
        max_sources: usize::from(cap.max_sources),
        max_turn_items: cap.max_turn_items,
        max_forecast_items: cap.max_forecast_items,
        processing,
        source_orders,
        turn_kinds: cap
            .turn_lengths
            .iter()
            .filter_map(|v| match v.as_str() {
                "one_item" => Some(TurnKind::OneItem),
                "episode_count" => Some(TurnKind::EpisodeCount),
                "approximate_time" => Some(TurnKind::ApproximateTime),
                _ => None,
            })
            .collect(),
        caught_up: cap
            .caught_up
            .iter()
            .map(|v| match v {
                wire::CaughtUpBehavior::Wait => CaughtUp::Wait,
                wire::CaughtUpBehavior::Repeat => CaughtUp::Repeat,
            })
            .collect(),
        refresh_seconds: cap.refresh_after_ms.div_ceil(1000),
        manual_watch: cap.manual_watch_commands,
        undo: cap.undo,
        follow: cap.follow,
    })
}
pub fn draft_request(
    draft: &Draft,
) -> PersonalResult<wire::PersonalChannelPreviewRequest> {
    let length = match draft.turn_kind {
        TurnKind::OneItem => wire::TurnLength::OneItem,
        TurnKind::EpisodeCount => wire::TurnLength::EpisodeCount {
            episodes: draft
                .episode_input
                .trim()
                .parse()
                .ok()
                .filter(|n| (1..=50).contains(n))
                .ok_or_else(|| protocol(false))?,
        },
        TurnKind::ApproximateTime => wire::TurnLength::ApproximateTime {
            target_ms: draft
                .approximate_time_ms()
                .ok_or_else(|| protocol(false))?,
        },
    };
    Ok(wire::PersonalChannelPreviewRequest {
        channel_id: draft.editing.map(|v| v.0),
        expected_definition_revision: draft.editing.map(|v| v.1),
        draft: wire::PersonalChannelDraft {
            title: draft.title.trim().into(),
            source_order: match draft.source_order {
                SourceOrder::Ordered => wire::SourceOrder::Ordered,
                SourceOrder::ShuffledRounds => {
                    wire::SourceOrder::ShuffledRounds
                }
            },
            turn_length: length,
            sources: draft
                .sources
                .iter()
                .map(|s| wire::SourceEntryDraft {
                    source_id: s.id,
                    source: match s.target {
                        SourceTarget::Collection(collection_id) => {
                            wire::PersonalChannelSource::Collection {
                                collection_id,
                            }
                        }
                        SourceTarget::Series(id) => {
                            wire::PersonalChannelSource::Series {
                                media_id: MediaID::Series(id),
                            }
                        }
                    },
                    collection_processing: match s.processing {
                        Processing::AfterEpisode => {
                            wire::CollectionProcessing::AfterEpisode
                        }
                        Processing::AfterTurn => {
                            wire::CollectionProcessing::AfterTurn
                        }
                        Processing::AfterSeries => {
                            wire::CollectionProcessing::AfterSeries
                        }
                    },
                    progress_policy: match s.progress {
                        Progress::Ordinary => ChannelProgressPolicy::Ordinary,
                        Progress::Independent => {
                            ChannelProgressPolicy::Independent
                        }
                    },
                    independent_start: s.start.map(|v| match v {
                        StartAt::FromOrdinary => {
                            wire::IndependentStart::FromOrdinary
                        }
                        StartAt::Beginning => wire::IndependentStart::Beginning,
                    }),
                    caught_up: match s.caught_up {
                        CaughtUp::Wait => wire::CaughtUpBehavior::Wait,
                        CaughtUp::Repeat => wire::CaughtUpBehavior::Repeat,
                    },
                })
                .collect(),
        },
    })
}
/// Read the guide in one projection when negotiated. The board still gets
/// full session state and future programming only when the user opens it.
async fn personal_directory(
    api: &PersonalChannelApi,
    capabilities: &wire::ChannelCapabilities,
    facts: &mut super::guide::GuideFacts,
) -> PersonalResult<(Vec<ChannelRow>, Option<Uuid>)> {
    let mut following_channel = None;
    if capabilities.schema_version == wire::CHANNEL_SCHEMA_VERSION
        && capabilities.directory_version
            == Some(wire::CHANNEL_DIRECTORY_VERSION)
        && let Some(page) = api.directory().await?
    {
        let mut rows = Vec::with_capacity(page.entries.len());
        for entry in page.entries {
            if !entry.archived
                && entry.kind == wire::ChannelDirectoryKindV1::Following
                && following_channel.replace(entry.id).is_some()
            {
                return Err(protocol(false));
            }
            facts.insert(entry.id, super::guide::Facts::from_directory(&entry));
            rows.push(ChannelRow {
                id: entry.id,
                title: entry.title,
                personal: entry.kind != wire::ChannelDirectoryKindV1::Finite,
                archived: entry.archived,
            });
        }
        return Ok((rows, following_channel));
    }

    // Legacy positions are optional. A failed mode read must still allow
    // viewing and editing definitions.
    let mut ambiguous_following = false;
    let (definitions, mode) = futures::join!(api.list(), api.mode());
    let rows = definitions?
        .into_iter()
        .map(|d| match d {
            wire::ChannelDocument::Finite(d) => {
                facts.insert(d.id, super::guide::Facts::from_lineup(&d));
                ChannelRow {
                    id: d.id,
                    title: d.preview.request.title,
                    personal: false,
                    archived: d.archived,
                }
            }
            wire::ChannelDocument::Personal(d) => {
                if !d.archived
                    && d.follow_role
                        == Some(wire::ChannelFollowRole::NormalPersonal)
                {
                    ambiguous_following |=
                        following_channel.replace(d.id).is_some();
                }
                facts.insert(
                    d.id,
                    super::guide::Facts::new(d.revision, d.sources.len()),
                );
                ChannelRow {
                    id: d.id,
                    title: d.title,
                    personal: true,
                    archived: d.archived,
                }
            }
        })
        .collect::<Vec<_>>();
    if let Ok(response) = mode {
        let active = response.mode.active_channel_id;
        for session in response.sessions {
            match session {
                wire::ChannelSessionDocument::Finite(s) => {
                    if let Some(entry) = facts.get_mut(&s.channel_id) {
                        entry.finite(&s, active == Some(s.channel_id));
                    }
                }
                wire::ChannelSessionDocument::Personal(s) => {
                    if let Some(entry) = facts.get_mut(&s.channel_id) {
                        entry.personal(&s, active == Some(s.channel_id));
                    }
                }
            }
        }
    }
    if ambiguous_following {
        return Err(protocol(false));
    }
    Ok((rows, following_channel))
}

async fn read(
    api: PersonalChannelApi,
    service: Arc<dyn ApiService>,
    search: Arc<SearchService>,
    request: ReadRequest,
    account_id: Uuid,
) -> PersonalResult<ReadResponse> {
    api.check_current()?;
    let negotiated = matches!(
        request,
        ReadRequest::Directory | ReadRequest::Watch(_) | ReadRequest::Following
    );
    let watch = matches!(request, ReadRequest::Watch(_));
    let result = read_current(&api, service, search, request, account_id).await;
    // Missing per-title watch state does not describe channel protocol
    // support. Still deliver the error and read every badge afresh.
    if negotiated
        && let Err(error) = &result
        && !(watch && error.status == Some(404))
    {
        api.forget_presentation_capabilities();
    }
    result
}

async fn read_current(
    api: &PersonalChannelApi,
    service: Arc<dyn ApiService>,
    search: Arc<SearchService>,
    request: ReadRequest,
    account_id: Uuid,
) -> PersonalResult<ReadResponse> {
    match request {
        ReadRequest::Build(request) => api
            .build_channel(&request)
            .await
            .map(|result| ReadResponse::Built(Box::new(result))),
        ReadRequest::Directory => {
            let capabilities = match api.presentation_capabilities().await {
                Ok(capabilities) => capabilities,
                Err(error) if error.status == Some(404) => {
                    wire::ChannelCapabilities::default()
                }
                Err(error) => return Err(error),
            };
            let ready =
                capabilities.personal_channels.as_ref().and_then(limits);
            let mut following_channel = None;
            let mut facts = super::guide::GuideFacts::new();
            let (channels, standard) = if ready.is_some() {
                let (directory, standard) = futures::join!(
                    personal_directory(api, &capabilities, &mut facts),
                    api.standard_desktop_capabilities()
                );
                let (rows, following) = directory?;
                following_channel = following;
                (rows, standard.unwrap_or(None))
            } else {
                let (definitions, mode) = futures::join!(
                    service.list_channels(),
                    service.channel_mode()
                );
                let rows = definitions
                    .map_err(read_error)?
                    .into_iter()
                    .map(|d| {
                        facts
                            .insert(d.id, super::guide::Facts::from_lineup(&d));
                        ChannelRow {
                            id: d.id,
                            title: d.preview.request.title,
                            personal: false,
                            archived: d.archived,
                        }
                    })
                    .collect::<Vec<_>>();
                if let Ok(response) = mode {
                    for session in response.sessions {
                        if let Some(entry) = facts.get_mut(&session.channel_id)
                        {
                            entry.finite(
                                &session,
                                response.mode.active_channel_id
                                    == Some(session.channel_id),
                            );
                        }
                    }
                }
                (rows, None)
            };
            api.check_current()?;
            Ok(ReadResponse::DirectoryStandard {
                builder: capabilities.builder_version
                    == Some(wire::builder::CHANNEL_BUILDER_VERSION),
                collection_lineups: capabilities.schema_version
                    == wire::CHANNEL_SCHEMA_VERSION
                    && capabilities
                        .collection_source
                        .as_ref()
                        .is_some_and(|v| v.supports_v1()),
                item_navigation: capabilities.item_navigation_version
                    == Some(1),
                facts,
                limits: ready,
                channels,
                standard,
                following_channel,
            })
        }
        ReadRequest::Session(id) => {
            let (definition, session) =
                futures::try_join!(api.definition(id), api.session(id))?;
            match (definition, session) {
                (
                    wire::ChannelDocument::Personal(d),
                    wire::ChannelSessionDocument::Personal(s),
                ) if d.id == id && s.channel_id == id => {
                    let labels = source_labels(api, account_id, &d).await?;
                    Ok(ReadResponse::Board(board(&d, Some(&s), &labels)?))
                }
                _ => Err(protocol(false)),
            }
        }
        ReadRequest::Forecast {
            channel_id,
            limit,
            source_titles,
        } => {
            let value = api.forecast(channel_id, limit).await?;
            Ok(ReadResponse::Forecast {
                channel_id,
                forecast: forecast(&value, &source_titles),
            })
        }
        ReadRequest::Preview(draft) => {
            let value = api.preview(&draft_request(&draft)?).await?;
            Ok(ReadResponse::Preview(adapt_preview(&draft, value)?))
        }
        ReadRequest::SelectionPreview {
            draft,
            edits,
            review,
        } => {
            let request = ferrex_player_api::channels::SelectionAwarePersonalPreviewRequestV1 {
                version: 1, preview: draft_request(&draft)?, edits,
            };
            match api.selection_preview(&request).await? {
                Some(value) => Ok(ReadResponse::SelectionPreview {
                    preview: adapt_preview(&draft, value.preview)?,
                    selections: Some(value.selections),
                    review,
                }),
                None if request.edits.is_empty() && !review => {
                    Ok(ReadResponse::SelectionPreview {
                        preview: adapt_preview(
                            &draft,
                            api.preview(&request.preview).await?,
                        )?,
                        selections: None,
                        review: false,
                    })
                }
                None => Ok(ReadResponse::SelectionUnavailable(draft.id)),
            }
        }
        ReadRequest::Selections { channel_id, cursor } => {
            Ok(ReadResponse::Selections(
                api.independent_selections(
                    channel_id,
                    Some(50),
                    cursor.as_deref(),
                )
                .await?,
            ))
        }
        ReadRequest::Activity { channel_id, cursor } => {
            Ok(ReadResponse::Activity(
                api.channel_activity(channel_id, Some(20), cursor.as_deref())
                    .await?,
            ))
        }
        ReadRequest::Picker { tab, query, cursor } => {
            let append = cursor.is_some();
            match tab {
                PickerTab::Collections => {
                    let (items, next_cursor) = search_collection_pages(
                        &query,
                        cursor,
                        |cursor| async move {
                            let value = api
                                .source_collections(cursor.as_deref())
                                .await?;
                            Ok((
                                value
                                    .collections
                                    .into_iter()
                                    .map(|c| PickerItem {
                                        series_key: None,
                                        target: SourceTarget::Collection(
                                            c.identity.id,
                                        ),
                                        title: c.title,
                                        subtitle: Some(format!(
                                            "{} {} · {}updated {}",
                                            c.item_count,
                                            if c.item_count == 1 {
                                                "item"
                                            } else {
                                                "items"
                                            },
                                            if c.owner.user_id
                                                == Some(account_id)
                                            {
                                                "Yours · "
                                            } else {
                                                ""
                                            },
                                            c.timestamps
                                                .updated_at
                                                .format("%b %-d, %Y"),
                                        )),
                                    })
                                    .collect(),
                                value.page.next_cursor,
                            ))
                        },
                    )
                    .await?;
                    api.check_current()?;
                    Ok(ReadResponse::Picker {
                        items,
                        next_cursor,
                        append,
                    })
                }
                PickerTab::Series => {
                    let value = search.search_page_with_filters(query.trim(), &[SearchField::Title], None,
                        ferrex_core::query::types::MediaFilters { media_type: Some(ferrex_core::query::types::MediaTypeFilter::Series), ..Default::default() },
                        true, 50, cursor).await.map_err(read_error)?;
                    let items = value
                        .results
                        .into_iter()
                        .filter_map(|r| {
                            let ferrex_core::player_prelude::Media::Series(
                                series,
                            ) = r.media_ref?
                            else {
                                return None;
                            };
                            if r.library_id != Some(series.library_id) {
                                return None;
                            }
                            Some(PickerItem {
                                target: SourceTarget::Series(series.id),
                                series_key: series_key(series.tmdb_id),
                                title: r.title,
                                subtitle: match (r.subtitle, r.year) {
                                    (Some(label), Some(year)) => {
                                        Some(format!("{label} · {year}"))
                                    }
                                    (None, Some(year)) => {
                                        Some(year.to_string())
                                    }
                                    (label, None) => label,
                                },
                            })
                        })
                        .collect();
                    api.check_current()?;
                    Ok(ReadResponse::Picker {
                        items,
                        next_cursor: value.next_cursor,
                        append,
                    })
                }
            }
        }
        ReadRequest::Watch(media) => {
            let capabilities = api.presentation_capabilities().await?;
            let ready =
                capabilities.personal_channels.as_ref().and_then(limits);
            let value = api.global_watch(vec![media]).await?;
            if value.version != 2
                || value
                    .items
                    .iter()
                    .any(|i| !i.canonical_media_key.is_valid())
                || !value.items.iter().any(|item| item.media_id == media)
            {
                return Err(protocol(false));
            }
            Ok(ReadResponse::WatchContext {
                limits: ready,
                items: value.items.into_iter().map(global).collect(),
            })
        }
        ReadRequest::Following => {
            let capabilities = match api.presentation_capabilities().await {
                Ok(value) => value,
                Err(error) if error.status == Some(404) => {
                    wire::ChannelCapabilities::default()
                }
                Err(error) => return Err(error),
            };
            let ready =
                capabilities.personal_channels.as_ref().and_then(limits);
            let members = if ready.as_ref().is_some_and(|l| l.follow) {
                let value = api.following().await?;
                if value.members.len() > 50 {
                    return Err(protocol(false));
                }
                // Check source IDs, canonical aliases and the single-channel
                // invariant together in FollowingCache::replace.
                value
                    .members
                    .into_iter()
                    .map(|m| FollowMembership {
                        canonical_series_key: m.canonical_series_key,
                        channel_id: m.channel_id,
                        source_id: m.source_id,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            api.check_current()?;
            Ok(ReadResponse::Following {
                limits: ready,
                members,
            })
        }
    }
}
const COLLECTION_SEARCH_PAGES: usize = 8;
async fn search_collection_pages<F, Fut>(
    query: &str,
    mut cursor: Option<String>,
    mut fetch: F,
) -> PersonalResult<(Vec<PickerItem>, Option<String>)>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<
            Output = PersonalResult<(Vec<PickerItem>, Option<String>)>,
        >,
{
    let query = query.trim().to_lowercase();
    let pages = if query.is_empty() {
        1
    } else {
        COLLECTION_SEARCH_PAGES
    };
    let mut items = Vec::new();
    let mut cursors = std::collections::HashSet::new();
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    if let Some(cursor) = &cursor {
        cursors.insert(cursor.clone());
    }
    for _ in 0..pages {
        let (page, next) = match tokio::time::timeout_at(
            deadline,
            fetch(cursor.clone()),
        )
        .await
        {
            Ok(result) => result?,
            Err(_) if cursor.is_some() => return Ok((items, cursor)),
            Err(_) => return Err(PersonalChannelError {
                code:
                    ferrex_player_api::channels::PersonalChannelCode::Transport,
                delivery: PersonalDelivery::ReadOnly,
                status: None,

                message: None,
            }),
        };
        if page.len() > 50 {
            return Err(protocol(false));
        }
        for item in page {
            if (query.is_empty() || item.title.to_lowercase().contains(&query))
                && !items
                    .iter()
                    .any(|old: &PickerItem| old.target == item.target)
            {
                items.push(item);
            }
        }
        cursor = next;
        let Some(next) = &cursor else {
            break;
        };
        if !cursors.insert(next.clone()) {
            return Err(protocol(false));
        }
        if items.len() >= 50 {
            break;
        }
    }
    Ok((items, cursor))
}

async fn source_labels(
    api: &PersonalChannelApi,
    account_id: Uuid,
    definition: &wire::PersonalChannelDefinitionV2,
) -> PersonalResult<HashMap<SourceTarget, String>> {
    if definition.sources.len() > 50 {
        return Err(protocol(false));
    }
    let mut labels = HashMap::new();
    let mut collections = std::collections::HashSet::new();
    let mut series = std::collections::HashSet::new();
    for source in &definition.sources {
        match source.source {
            wire::PersonalChannelSource::Collection { collection_id } => {
                collections.insert(collection_id);
                labels.insert(
                    SourceTarget::Collection(collection_id),
                    "Collection name unavailable".into(),
                );
            }
            wire::PersonalChannelSource::Series {
                media_id: MediaID::Series(id),
            } => {
                series.insert(MediaID::Series(id));
                labels.insert(
                    SourceTarget::Series(id),
                    "Series name unavailable".into(),
                );
            }
            _ => return Err(protocol(false)),
        }
    }
    let mut collection_labels = HashMap::new();
    let collection_reads = async {
        let mut reads = futures::stream::iter(collections)
            .map(|id| async move { (id, api.source_collection(id).await) })
            .buffer_unordered(4);
        while let Some((id, result)) = reads.next().await {
            if let Ok(value) = result {
                let summary = value.collection.summary;
                if summary.identity.id == id && !summary.title.trim().is_empty()
                {
                    collection_labels
                        .insert(SourceTarget::Collection(id), summary.title);
                }
            }
        }
    };
    let series_reads = async {
        if series.is_empty() {
            return HashMap::new();
        }
        let Ok(response) = api
            .source_series_names(account_id, series.into_iter().collect())
            .await
        else {
            return HashMap::new();
        };
        response
            .items
            .into_iter()
            .filter_map(|item| {
                let MediaID::Series(id) = item.media_id else {
                    return None;
                };
                let summary = item.summary?;
                (!summary.title.trim().is_empty())
                    .then_some((SourceTarget::Series(id), summary.title))
            })
            .collect()
    };
    // A slow/unavailable metadata source must not hold the whole Board forever.
    // Completed authorized names survive the deadline; missing names stay explicit.
    let (_, series_labels) = futures::join!(
        tokio::time::timeout(
            std::time::Duration::from_secs(8),
            collection_reads
        ),
        tokio::time::timeout(std::time::Duration::from_secs(8), series_reads),
    );
    labels.extend(collection_labels);
    if let Ok(series_labels) = series_labels {
        labels.extend(series_labels);
    }
    api.check_current()?;
    Ok(labels)
}
fn adapt_preview(
    draft: &Draft,
    value: wire::PersonalChannelPreviewV2,
) -> PersonalResult<Preview> {
    let request = draft_request(draft)?;
    if value.schema_version != 2
        || value.draft != request.draft
        || value.channel_id != request.channel_id
        || value.expected_definition_revision
            != request.expected_definition_revision
        || value.preview_id.is_nil()
        || value.content_hash.is_empty()
    {
        return Err(protocol(false));
    }
    let mut initialization = HashMap::new();
    for row in &value.initialization {
        if !draft.sources.iter().any(|s| s.id == row.source_id) {
            return Err(protocol(false));
        }
        let next = match row.disposition {
            wire::InitializationDisposition::RequiresChoice => {
                InitializationHint::RequiresChoice
            }
            wire::InitializationDisposition::RetainExisting => {
                InitializationHint::RetainExisting
            }
            wire::InitializationDisposition::Initialize => {
                InitializationHint::Initialize
            }
        };
        initialization
            .entry(row.source_id)
            .and_modify(|old| {
                *old = if *old == InitializationHint::RequiresChoice
                    || next == InitializationHint::RequiresChoice
                {
                    InitializationHint::RequiresChoice
                } else if *old != next {
                    InitializationHint::Mixed
                } else {
                    next
                };
            })
            .or_insert(next);
    }
    let names = draft
        .sources
        .iter()
        .map(|s| (s.id, s.title.clone()))
        .collect();
    Ok(Preview {
        id: value.preview_id,
        expires_at: value.expires_at,
        content_hash: value.content_hash,
        draft_id: draft.id,
        generation: draft.generation,
        initialization,
        forecast: forecast(&value.forecast, &names),
    })
}

fn prepare(
    api: &PersonalChannelApi,
    id: Uuid,
    payload: &WritePayload,
) -> PersonalResult<PreparedWrite> {
    match payload {
        WritePayload::Save { draft, preview } => {
            if !preview.can_save(draft, super::now_ms()) {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                ));
            }
            match draft.editing {
                Some((channel, expected_revision)) => api
                    .prepare_update(
                        channel,
                        &wire::UpdateChannelRequest {
                            preview_id: preview.id,
                            command_id: id,
                            expected_revision,
                        },
                    )
                    .map(PreparedWrite::Save),
                None => api
                    .prepare_save(&wire::SaveChannelRequest {
                        preview_id: preview.id,
                        command_id: id,
                    })
                    .map(PreparedWrite::Save),
            }
        }
        WritePayload::Manual {
            media_id,
            expected_revision,
            action,
            ..
        } => api
            .prepare_watch(&watch::WatchCommandRequest {
                version: 1,
                command_id: id,
                command: match action {
                    ManualAction::Watched => watch::WatchCommand::MarkWatched {
                        media_id: *media_id,
                        expected_revision: *expected_revision,
                    },
                    ManualAction::Unwatched => {
                        watch::WatchCommand::MarkUnwatched {
                            media_id: *media_id,
                            expected_revision: *expected_revision,
                        }
                    }
                    ManualAction::Undo { action_id } => {
                        watch::WatchCommand::Undo {
                            action_id: *action_id,
                        }
                    }
                },
            })
            .map(PreparedWrite::Manual),
        WritePayload::Follow { series_id, .. } => api
            .prepare_follow(&wire::FollowChannelRequest {
                command_id: id,
                media_id: MediaID::Series(*series_id),
            })
            .map(PreparedWrite::Follow),
    }
}
async fn write(
    api: PersonalChannelApi,
    id: Uuid,
    payload: WritePayload,
    prepared: PreparedWrite,
    labels: HashMap<SourceTarget, String>,
) -> PersonalResult<WriteResponse> {
    match (payload, prepared) {
        (WritePayload::Save { draft, .. }, PreparedWrite::Save(prepared)) => {
            let wire::ChannelDocument::Personal(definition) =
                api.execute(&prepared).await?
            else {
                return Err(protocol(true));
            };
            let expected = draft_request(&draft)?.draft;
            let revision =
                draft.editing.map_or(Some(1), |(_, rev)| rev.checked_add(1));
            if definition.schema_version != 2
                || definition.id.is_nil()
                || definition.archived
                || draft.editing.is_some_and(|(id, _)| definition.id != id)
                || Some(definition.revision) != revision
                || definition.title != expected.title
                || definition.sources != expected.sources
                || definition.source_order != expected.source_order
                || definition.turn_length != expected.turn_length
            {
                return Err(protocol(true));
            }
            Ok(WriteResponse::Saved {
                board: board(&definition, None, &labels)?,
            })
        }
        (
            WritePayload::Manual {
                media_id,
                canonical_key,
                action,
                ..
            },
            PreparedWrite::Manual(prepared),
        ) => {
            let response = api.execute(&prepared).await?;
            if response.command_id != id
                || !response.committed
                || response.action_id.is_nil()
                || response
                    .items
                    .iter()
                    .any(|i| !i.canonical_media_key.is_valid())
                || !response.items.iter().any(|i| {
                    i.media_id == media_id
                        && i.canonical_media_key.storage_key() == canonical_key
                })
                || match action {
                    ManualAction::Undo { action_id } => {
                        response.undone_action_id != Some(action_id)
                    }
                    _ => response.undone_action_id.is_some(),
                }
            {
                return Err(protocol(true));
            }
            Ok(WriteResponse::Manual {
                media_id,
                action_id: response.action_id,
                items: response.items.into_iter().map(global).collect(),
                undoable: !matches!(action, ManualAction::Undo { .. }),
            })
        }
        (
            WritePayload::Follow { series_id, .. },
            PreparedWrite::Follow(prepared),
        ) => {
            let value = api.execute(&prepared).await?;
            if value.channel.id.is_nil()
                || value.source_id.is_nil()
                || !value.canonical_series_key.is_valid()
                || value.channel.follow_role
                    != Some(wire::ChannelFollowRole::NormalPersonal)
                || !value.channel.sources.iter().any(|s| {
                    s.source_id == value.source_id
                        && s.progress_policy == ChannelProgressPolicy::Ordinary
                })
            {
                return Err(protocol(true));
            }
            Ok(WriteResponse::Followed {
                series_id,
                canonical_series_key: value.canonical_series_key,
                channel_id: value.channel.id,
                source_id: value.source_id,
                definition_revision: value.channel.revision,
            })
        }
        _ => Err(protocol(true)),
    }
}
pub(super) fn start_at(value: wire::IndependentStart) -> StartAt {
    match value {
        wire::IndependentStart::FromOrdinary => StartAt::FromOrdinary,
        wire::IndependentStart::Beginning => StartAt::Beginning,
    }
}
pub(super) fn caught_up(value: wire::CaughtUpBehavior) -> CaughtUp {
    match value {
        wire::CaughtUpBehavior::Wait => CaughtUp::Wait,
        wire::CaughtUpBehavior::Repeat => CaughtUp::Repeat,
    }
}
pub(super) fn turn_size(value: wire::TurnLength) -> TurnSize {
    match value {
        wire::TurnLength::OneItem => TurnSize::OneItem,
        wire::TurnLength::EpisodeCount { episodes } => {
            TurnSize::EpisodeCount(episodes)
        }
        wire::TurnLength::ApproximateTime { target_ms } => {
            TurnSize::ApproximateTime(target_ms)
        }
    }
}
pub(super) fn progress(value: ChannelProgressPolicy) -> Progress {
    match value {
        ChannelProgressPolicy::Ordinary => Progress::Ordinary,
        ChannelProgressPolicy::Independent => Progress::Independent,
    }
}
pub(super) fn processing(value: wire::CollectionProcessing) -> Processing {
    match value {
        wire::CollectionProcessing::AfterEpisode => Processing::AfterEpisode,
        wire::CollectionProcessing::AfterTurn => Processing::AfterTurn,
        wire::CollectionProcessing::AfterSeries => Processing::AfterSeries,
    }
}
pub(super) fn order(value: wire::SourceOrder) -> SourceOrder {
    match value {
        wire::SourceOrder::Ordered => SourceOrder::Ordered,
        wire::SourceOrder::ShuffledRounds => SourceOrder::ShuffledRounds,
    }
}
fn subtitle(key: wire::CanonicalMediaKey) -> Option<String> {
    match key {
        wire::CanonicalMediaKey::Episode {
            season_number,
            episode_number,
            ..
        } => Some(format!("S{season_number:02} E{episode_number:02}")),
        _ => None,
    }
}
fn forecast(
    value: &wire::ChannelForecastV2,
    names: &HashMap<Uuid, String>,
) -> ForecastView {
    ForecastView {
        revision: value.forecast_revision.clone(),
        definition_revision: value.definition_revision,
        scheduler_revision: value.scheduler_revision,
        watch_revision: value.watch_revision,
        policy_revision: value.policy_revision,
        corpus_revision: value.corpus_revision,
        evaluated_at: value.evaluated_at,
        valid_until: Some(super::forecast_deadline(value.refresh_after_ms)),
        stale: value.stale,
        turns: value
            .turns
            .iter()
            .map(|t| TurnView {
                key: t.preview_turn_key.clone(),
                source_id: t.source_id,
                source_title: names
                    .get(&t.source_id)
                    .cloned()
                    .unwrap_or_else(|| "Source".into()),
                progress: progress(t.progress_policy),
                partial: t.partial,
                items: t
                    .items
                    .iter()
                    .map(|i| ItemView {
                        media_id: i.media_id,
                        title: i.title.clone(),
                        subtitle: subtitle(i.canonical_media_key),
                        duration_ms: i.duration_ms,
                        position_ms: i.resume_position_ms,
                        occurrence_id: None,
                    })
                    .collect(),
            })
            .collect(),
        notices: value
            .notices
            .iter()
            .map(|n| SourceNoticeView {
                source_id: n.source_id,
                message: n.message.clone(),
                state: match n.state {
                    wire::SourceReadiness::Ready => SourceAvailability::Ready,
                    wire::SourceReadiness::Waiting => {
                        SourceAvailability::Waiting
                    }
                    wire::SourceReadiness::Unavailable => {
                        SourceAvailability::Unavailable
                    }
                    wire::SourceReadiness::NeedsStartingPoint => {
                        SourceAvailability::NeedsStartingPoint
                    }
                },
            })
            .collect(),
        has_more: value.has_more,
    }
}
pub fn board(
    definition: &wire::PersonalChannelDefinitionV2,
    session: Option<&wire::PersonalChannelSessionV2>,
    labels: &HashMap<SourceTarget, String>,
) -> PersonalResult<Board> {
    if definition.schema_version != 2
        || definition.id.is_nil()
        || definition.archived
        || session.is_some_and(|s| {
            s.schema_version != 2
                || s.channel_id != definition.id
                || s.definition_revision > definition.revision
                || s.current_turn
                    .as_ref()
                    .is_some_and(|t| usize::from(s.item_index) >= t.items.len())
        })
    {
        return Err(protocol(false));
    }
    let sources: Vec<_> = definition
        .sources
        .iter()
        .map(|s| {
            let target = match s.source {
                wire::PersonalChannelSource::Collection { collection_id } => {
                    SourceTarget::Collection(collection_id)
                }
                wire::PersonalChannelSource::Series {
                    media_id: MediaID::Series(id),
                } => SourceTarget::Series(id),
                _ => return Err(protocol(false)),
            };
            Ok(DraftSource {
                id: s.source_id,
                title: labels.get(&target).cloned().unwrap_or_else(|| {
                    match target {
                        SourceTarget::Collection(_) => {
                            "Saved collection".into()
                        }
                        _ => "Series".into(),
                    }
                }),
                target,
                progress: progress(s.progress_policy),
                start: s.independent_start.map(start_at),
                processing: processing(s.collection_processing),
                caught_up: caught_up(s.caught_up),
            })
        })
        .collect::<PersonalResult<_>>()?;
    let names: HashMap<_, _> =
        sources.iter().map(|s| (s.id, s.title.clone())).collect();
    let replaying = session.is_some_and(|s| s.replaying_item());
    let current = session.and_then(|s| {
        s.current_turn.as_ref().map(|t| TurnView {
            key: t.turn_id.to_string(),
            source_id: t.source_id,
            source_title: names
                .get(&t.source_id)
                .cloned()
                .unwrap_or_else(|| "Current source".into()),
            progress: progress(t.progress_policy),
            partial: false,
            items: t
                .items
                .iter()
                // Appended only for display. The server still owns all
                // navigation, and this delivery can belong to another turn.
                .chain(s.next_item.iter().filter(|next| {
                    replaying
                        && t.items.iter().all(|item| {
                            item.occurrence_id != next.occurrence_id
                        })
                }))
                .enumerate()
                .map(|(index, i)| {
                    if s.item_withdrawn(i.occurrence_id) {
                        return ItemView {
                            media_id: MediaID::default(),
                            title: "Unavailable programme".into(),
                            subtitle: None,
                            duration_ms: None,
                            position_ms: 0,
                            occurrence_id: None,
                        };
                    }
                    ItemView {
                        media_id: i.media_id,
                        title: i.title.clone(),
                        subtitle: subtitle(i.canonical_media_key),
                        duration_ms: if index == usize::from(s.item_index) {
                            s.duration_ms.or(i.duration_ms)
                        } else {
                            i.duration_ms
                        },
                        position_ms: if index == usize::from(s.item_index) {
                            s.position_ms
                        } else {
                            i.initial_position_ms
                        },
                        occurrence_id: Some(i.occurrence_id),
                    }
                })
                .collect(),
        })
    });
    Ok(Board {
        channel_id: definition.id,
        definition_revision: definition.revision,
        session_revision: session.map_or(0, |s| s.revision),
        title: definition.title.clone(),
        sources,
        source_order: order(definition.source_order),
        turn_size: turn_size(definition.turn_length),
        status: match session.map(|s| s.status) {
            Some(wire::PersonalSessionStatus::Playing) => {
                PlaybackStatus::Playing
            }
            Some(wire::PersonalSessionStatus::Waiting) => {
                PlaybackStatus::Waiting
            }
            Some(wire::PersonalSessionStatus::NeedsAttention) => {
                PlaybackStatus::NeedsAttention
            }
            _ if current.is_some() => PlaybackStatus::Paused,
            _ => PlaybackStatus::Ready,
        },
        has_started: current.is_some(),
        replaying,
        current,
        item_index: session.map_or(0, |s| usize::from(s.item_index)),
        future: session.map_or_else(ForecastView::default, |s| {
            forecast(&s.future, &names)
        }),
    })
}
fn global(item: watch::GlobalWatchItem) -> GlobalItem {
    GlobalItem {
        media_id: item.media_id,
        canonical_key: item.canonical_media_key.storage_key(),
        watched: item.is_watched,
        completion_count: item.completion_count,
        revision: item.revision,
    }
}

#[cfg(test)]
pub(crate) mod directory_tests {
    use super::*;
    use ferrex_player_api::{
        ApiClient,
        adapters::ApiClientAdapter,
        testing::http::{Http, Reply},
    };
    use std::time::{Duration, Instant};

    #[test]
    fn malformed_optional_cover_keeps_the_row_and_requires_a_separate_read() {
        let valid = guide_entry(11);
        for value in [
            serde_json::json!({"revision":1,"poster":{"iid":Uuid::nil()}}),
            serde_json::json!(true),
            serde_json::Value::Null,
        ] {
            let mut row = serde_json::to_value(&valid).unwrap();
            row["artwork"] = value;
            let decoded: wire::ChannelDirectoryEntryV1 =
                serde_json::from_value(row).unwrap();
            assert_eq!(decoded, valid);
        }
    }

    fn guide_entry(id: u128) -> wire::ChannelDirectoryEntryV1 {
        wire::ChannelDirectoryEntryV1 {
            access: None,
            id: Uuid::from_u128(id),
            revision: 5,
            title: format!("Channel {id}"),
            kind: wire::ChannelDirectoryKindV1::Personal,
            count: 3,
            archived: false,
            selected: false,
            state: wire::ChannelDirectoryStateV1::Ready,
            artwork: None,
        }
    }

    fn advertised(reply: impl Fn() -> Reply + Send + Sync + 'static) -> Http {
        Http::new(move |request| {
            match request.target.split('?').next().unwrap() {
                "/api/v1/channels/capabilities" => {
                    Reply::data(wire::ChannelCapabilities {
                        directory_version: Some(1),
                        ..directory_capabilities()
                    })
                }
                "/api/v1/channels/directory" => reply(),
                "/api/v1/watch/global/query" => {
                    Reply::error(404, "channel_target_unavailable")
                }
                "/api/v1/channels/following" => {
                    Reply::data(wire::FollowingResponse { members: vec![] })
                }
                _ => directory_reply(&request.target),
            }
        })
    }

    #[tokio::test]
    async fn following_and_guide_share_only_negotiation_until_a_failed_read_or_new_login()
     {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let reads = AtomicUsize::new(0);
        let http = advertised(move || {
            if reads.fetch_add(1, SeqCst) == 1 {
                return Reply::error(403, "denied");
            }
            Reply::data(wire::ChannelDirectoryV1 {
                version: 1,
                entries: vec![guide_entry(1)],
            })
        });
        let client = client(&http).await;
        let api = client.personal_channel_api().unwrap();
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(client.clone()));
        let count = |path: &str| {
            http.seen()
                .iter()
                .filter(|r| r.target.split('?').next() == Some(path))
                .count()
        };
        let caps = "/api/v1/channels/capabilities";
        let guide = "/api/v1/channels/directory";
        read(
            api.clone(),
            service.clone(),
            Arc::new(SearchService::new(Some(service), None)),
            ReadRequest::Following,
            Uuid::nil(),
        )
        .await
        .unwrap();
        directory(client.clone()).await.unwrap();
        assert_eq!((count(caps), count(guide)), (1, 1));
        // A playback or authoring preflight still reads the server.
        api.capabilities().await.unwrap();
        assert_eq!(count(caps), 2);
        assert!(directory(client.clone()).await.is_err());
        directory(client.clone()).await.unwrap();
        assert_eq!((count(caps), count(guide)), (3, 3));

        client.set_token(client.get_token().await).await;
        assert!(api.presentation_capabilities().await.is_err());
        directory(client).await.unwrap();
        assert_eq!((count(caps), count(guide)), (4, 4));
    }

    #[tokio::test]
    async fn fresh_receiver_check_can_inform_a_guide_despite_a_missing_badge() {
        let http = advertised(|| {
            Reply::data(wire::ChannelDirectoryV1 {
                version: 1,
                entries: vec![guide_entry(1)],
            })
        });
        let client = client(&http).await;
        let api = client.personal_channel_api().unwrap();
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(client.clone()));
        api.receipt_only_supported().await.unwrap();
        for _ in 0..2 {
            let badge = read(
                api.clone(),
                service.clone(),
                Arc::new(SearchService::new(Some(service.clone()), None)),
                ReadRequest::Watch(MediaID::Movie(ferrex_model::MovieID(
                    Uuid::from_u128(73),
                ))),
                Uuid::nil(),
            )
            .await;
            assert!(matches!(badge,Err(e) if e.status==Some(404)));
        }
        directory(client).await.unwrap();
        let count = |path: &str| {
            http.seen()
                .iter()
                .filter(|r| r.target.split('?').next() == Some(path))
                .count()
        };
        assert_eq!(count("/api/v1/watch/global/query"), 2);
        assert_eq!(count("/api/v1/channels/directory"), 1);
        assert_eq!(count("/api/v1/channels/capabilities"), 1);
        api.receipt_only_supported().await.unwrap();
        assert_eq!(count("/api/v1/channels/capabilities"), 2);
    }

    #[tokio::test]
    async fn guide_projects_only_current_facts_without_reading_playback_mode() {
        let episode =
            MediaID::Episode(ferrex_model::EpisodeID(Uuid::from_u128(77)));
        let http = advertised(move || {
            Reply::data(wire::ChannelDirectoryV1 {
                version: 1,
                entries: vec![
                    wire::ChannelDirectoryEntryV1 {
                        kind: wire::ChannelDirectoryKindV1::Finite,
                        state:
                            wire::ChannelDirectoryStateV1::CollectionUnavailable,
                        archived: true,
                        ..guide_entry(1)
                    },
                    wire::ChannelDirectoryEntryV1 {
                        kind: wire::ChannelDirectoryKindV1::Following,
                        state: wire::ChannelDirectoryStateV1::Current {
                            media_id: episode,
                            title: "Current programme".into(),
                            position_ms: 12000,
                            duration_ms: Some(93000),
                        },
                        selected: true,
                        artwork: Some(Default::default()),
                        ..guide_entry(2)
                    },
                ],
            })
        });
        let ReadResponse::DirectoryStandard {
            channels,
            facts,
            following_channel,
            ..
        } = directory(client(&http).await).await.unwrap()
        else {
            panic!("negotiated guide")
        };
        assert_eq!(channels.len(), 2);
        assert!(!channels[0].personal && channels[0].archived);
        assert!(facts[&channels[0].id].collection_unavailable);
        assert!(facts[&channels[0].id].artwork.is_none());
        assert_eq!(facts[&channels[1].id].artwork, Some(Default::default()));
        assert!(channels[1].personal);
        assert_eq!(following_channel, Some(channels[1].id));
        let current = &facts[&channels[1].id];
        assert_eq!(current.current_media, Some(episode));
        assert_eq!(current.title.as_deref(), Some("Current programme"));
        assert_eq!((current.position, current.duration), (12000, Some(93000)));
        assert_eq!(
            (current.revision, current.count, current.selected),
            (5, 3, true)
        );
        let requests = http.seen();
        assert_eq!(requests.len(), 3);
        assert!(requests.iter().all(|r| r.method == "GET"));
        let request = requests
            .iter()
            .find(|r| r.target.starts_with("/api/v1/channels/directory?"))
            .unwrap();
        assert!(
            request.target.contains("personal_channels_version=1")
                && request.target.contains("collection_source_version=1")
        );
    }

    #[tokio::test]
    async fn guide_allows_missing_route_fallback_but_rejects_denial_and_duplicate_entries()
     {
        let missing = advertised(|| Reply::error(404, "unsupported"));
        assert!(matches!(directory(client(&missing).await).await.unwrap(),
            ReadResponse::DirectoryStandard{channels,..} if channels.len()==20));
        assert_eq!(
            missing
                .seen()
                .iter()
                .filter(|r| r.target.starts_with("/api/v1/channel-mode?"))
                .count(),
            1
        );

        for http in [
            advertised(|| Reply::error(403, "denied")),
            advertised(|| {
                Reply::data(wire::ChannelDirectoryV1 {
                    version: 2,
                    entries: vec![guide_entry(1)],
                })
            }),
            advertised(|| {
                Reply::data(wire::ChannelDirectoryV1 {
                    version: 1,
                    entries: (1..=2)
                        .map(|id| wire::ChannelDirectoryEntryV1 {
                            kind: wire::ChannelDirectoryKindV1::Following,
                            ..guide_entry(id)
                        })
                        .collect(),
                })
            }),
            advertised(|| {
                Reply::data(wire::ChannelDirectoryV1 {
                    version: 1,
                    entries: vec![guide_entry(1), guide_entry(1)],
                })
            }),
        ] {
            assert!(directory(client(&http).await).await.is_err());
            assert!(
                !http
                    .seen()
                    .iter()
                    .any(|r| r.target.starts_with("/api/v1/channels?")
                        || r.target.starts_with("/api/v1/channel-mode?"))
            );
        }
    }

    #[tokio::test]
    async fn directory_reads_start_before_optional_features_are_known() {
        let (release, held) = std::sync::mpsc::channel();
        let held = std::sync::Mutex::new(Some(held));
        let (send, mut started) = tokio::sync::mpsc::unbounded_channel();
        let http = Http::new(move |request| {
            let path = request.target.split('?').next().unwrap();
            let mut reply = directory_reply(path);
            if path.ends_with("/standard-desktop/capabilities") {
                reply.body_gate = Some((
                    Default::default(),
                    held.lock().unwrap().take().unwrap(),
                ));
            }
            if path != "/api/v1/channels/capabilities" {
                send.send(path.to_owned()).unwrap();
            }
            reply
        });
        let read = directory(client(&http).await);
        let unblock = async {
            let mut paths = Vec::new();
            for _ in 0..3 {
                paths.push(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(4),
                        started.recv(),
                    )
                    .await
                    .expect(
                        "directory reads must overlap optional capabilities",
                    )
                    .unwrap(),
                );
            }
            release.send(()).unwrap();
            assert!(paths.iter().any(|p| p == "/api/v1/channels"));
            assert!(paths.iter().any(|p| p == "/api/v1/channel-mode"));
        };
        let (result, ()) = tokio::join!(read, unblock);
        assert!(matches!(result.unwrap(), ReadResponse::DirectoryStandard {
            channels, limits: Some(_), standard: None, ..
        } if channels.len() == 20));
    }

    pub(crate) fn directory_capabilities() -> wire::ChannelCapabilities {
        wire::ChannelCapabilities {
            personal_channels: Some(wire::PersonalChannelsCapability {
                version: 1,
                definition_schema_version: 2,
                session_schema_version: 2,
                source_orders: vec![wire::SourceOrder::Ordered],
                turn_lengths: vec!["one_item".into()],
                collection_processing: vec![
                    wire::CollectionProcessing::AfterEpisode,
                ],
                progress_policies: vec![
                    ChannelProgressPolicy::Ordinary,
                    ChannelProgressPolicy::Independent,
                ],
                independent_start: vec![
                    wire::IndependentStart::Beginning,
                    wire::IndependentStart::FromOrdinary,
                ],
                caught_up: vec![wire::CaughtUpBehavior::Wait],
                follow: true,
                identified_ordinary_viewings: true,
                manual_watch_commands: true,
                bulk_watch_commands: true,
                undo: true,
                max_sources: 50,
                max_turn_items: 50,
                max_forecast_items: 50,
                refresh_after_ms: 30000,
            }),
            ..Default::default()
        }
    }

    fn directory_reply(path: &str) -> Reply {
        match path.split('?').next().unwrap() {
            "/api/v1/channels/capabilities" => {
                Reply::data(directory_capabilities())
            }
            "/api/v1/channels/standard-desktop/capabilities" => {
                Reply::error(404, "unsupported")
            }
            "/api/v1/channels" => Reply::data(
                (1..=20)
                    .map(|i| {
                        wire::ChannelDocument::Personal(
                            wire::PersonalChannelDefinitionV2 {
                                id: Uuid::from_u128(i),
                                schema_version: 2,
                                revision: 1,
                                title: format!("Channel {i}"),
                                archived: false,
                                source_order: wire::SourceOrder::Ordered,
                                turn_length: wire::TurnLength::OneItem,
                                sources: vec![],
                                follow_role: None,
                            },
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            "/api/v1/channel-mode" => {
                Reply::data(wire::ChannelModeResponse::default())
            }
            _ => panic!("unexpected directory read"),
        }
    }

    async fn client(http: &Http) -> Arc<ApiClient> {
        let client = Arc::new(ApiClient::new(http.url.clone()));
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        client
    }

    async fn directory(client: Arc<ApiClient>) -> PersonalResult<ReadResponse> {
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(client.clone()));
        read(
            client.personal_channel_api().unwrap(),
            service.clone(),
            Arc::new(SearchService::new(Some(service), None)),
            ReadRequest::Directory,
            Uuid::nil(),
        )
        .await
    }

    #[tokio::test]
    async fn a_late_guide_cannot_restore_content_after_sign_out() {
        let (release, held) = std::sync::mpsc::channel();
        let held = std::sync::Mutex::new(Some(held));
        let ready = Arc::new(tokio::sync::Notify::new());
        let signal = ready.clone();
        let http = advertised(move || {
            let mut reply = Reply::data(wire::ChannelDirectoryV1 {
                version: 1,
                entries: vec![guide_entry(1)],
            });
            reply.body_gate =
                Some((signal.clone(), held.lock().unwrap().take().unwrap()));
            reply
        });
        let client = client(&http).await;
        let logout = async {
            tokio::time::timeout(Duration::from_secs(3), ready.notified())
                .await
                .unwrap();
            client.set_token(None).await;
            let _ = release.send(());
        };
        let (result, ()) = tokio::join!(directory(client.clone()), logout);
        assert!(result.is_err());
        assert_eq!(
            http.seen()
                .iter()
                .filter(|r| r.target.starts_with("/api/v1/channels/directory?"))
                .count(),
            1
        );
        assert!(
            !http
                .seen()
                .iter()
                .any(|r| r.target.starts_with("/api/v1/channels?")
                    || r.target.starts_with("/api/v1/channel-mode?"))
        );
    }

    #[tokio::test]
    #[ignore = "explicit desktop channel negotiation and directory profile"]
    async fn first_display_profile_channels() {
        for negotiated in [false, true] {
            let name = if negotiated {
                "channels_directory"
            } else {
                "channels"
            };
            for delay_ms in [0, 60] {
                let http = Http::new(move |request| {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    match request.target.split('?').next().unwrap() {
                        "/api/v1/channels/capabilities" if negotiated => {
                            Reply::data(wire::ChannelCapabilities {
                                directory_version: Some(1),
                                ..directory_capabilities()
                            })
                        }
                        "/api/v1/channels/directory" if negotiated => {
                            Reply::data(wire::ChannelDirectoryV1 {
                                version: 1,
                                entries: (1..=20)
                                    .map(|i| wire::ChannelDirectoryEntryV1 {
                                        revision: 1,
                                        count: 0,
                                        ..guide_entry(i)
                                    })
                                    .collect(),
                            })
                        }
                        path => directory_reply(path),
                    }
                });
                for run in 0..5 {
                    let client = client(&http).await;
                    let start = Instant::now();
                    let result = directory(client).await.unwrap();
                    let elapsed = start.elapsed().as_secs_f64() * 1000.;
                    assert!(
                        matches!(result,ReadResponse::DirectoryStandard{channels,limits:Some(_),..} if channels.len()==20)
                    );
                    println!(
                        "FIRST_DISPLAY {name} delay_ms={delay_ms} run={run} data_ms={elapsed:.2}"
                    );
                }
                assert_eq!(
                    http.seen().len(),
                    5 * if negotiated { 3 } else { 4 }
                );
            }
        }
    }
}

#[cfg(test)]
mod source_successor_tests {
    use super::*;
    fn collection(id: u128, title: &str) -> PickerItem {
        PickerItem {
            series_key: None,
            target: SourceTarget::Collection(
                ferrex_core::api::types::collections::CollectionId(
                    Uuid::from_u128(id),
                ),
            ),
            title: title.into(),
            subtitle: None,
        }
    }
    #[tokio::test]
    async fn personal_source_search_finds_named_collection_after_first_page() {
        let mut pages = std::collections::VecDeque::from([
            (vec![collection(1, "Other")], Some("second-page".into())),
            (vec![collection(2, "Saved Favorites")], None),
        ]);
        let mut cursors = Vec::new();
        let (items, next) =
            search_collection_pages("favorites", None, |cursor| {
                cursors.push(cursor);
                std::future::ready(Ok(pages.pop_front().unwrap()))
            })
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Saved Favorites");
        assert_eq!(cursors, vec![None, Some("second-page".into())]);
        assert!(next.is_none());
    }
    #[tokio::test]
    async fn personal_source_search_retains_continuation_at_bounded_scan_limit()
    {
        let mut reads = 0;
        let (items, next) = search_collection_pages("unseen", None, |_| {
            reads += 1;
            std::future::ready(Ok((
                vec![collection(reads as u128, "Other")],
                Some(format!("page-{reads}")),
            )))
        })
        .await
        .unwrap();
        assert_eq!(reads, COLLECTION_SEARCH_PAGES);
        assert!(items.is_empty());
        assert_eq!(next, Some(format!("page-{COLLECTION_SEARCH_PAGES}")));
    }
    #[tokio::test]
    async fn personal_source_search_refuses_cursor_cycle() {
        let mut reads = 0;
        let result = search_collection_pages("unseen", None, |_| {
            reads += 1;
            std::future::ready(Ok((Vec::new(), Some("repeated".into()))))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(reads, 2);
    }
}
