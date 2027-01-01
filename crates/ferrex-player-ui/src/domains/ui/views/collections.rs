//! The page with all collections, the page of one, and how they are told in
//! words.
mod directory;
mod library;
pub(super) use directory::Cards;
pub use library::geometry;

use chrono::{DateTime, Utc};
use ferrex_core::{
    api::types::collections::{
        CollectionDetail, CollectionDuplicatePolicy, CollectionId,
        CollectionKind, CollectionLimitPolicy, CollectionLimitWindow,
        CollectionMaterializationState, CollectionMediaKind,
        CollectionMediaScope, CollectionMember,
        CollectionMemberAvailabilityStatus, CollectionMemberKey,
        CollectionPresentationMode, CollectionRuleField,
        CollectionRuleOperator, CollectionRulePredicate, CollectionRuleValue,
        CollectionSortDirection, CollectionSortKey, CollectionSortPolicy,
        CollectionSource, CollectionSummary, CollectionVisibility,
        DynamicCollectionRule, ShelfPlacement,
    },
    player_prelude::{EpisodeID, MovieID, SeriesID},
};
use ferrex_model::MediaID;
use ferrex_player_kit::{action, failed, loading, statement};
use iced::{Element, Length, widget::column};

use crate::{
    domains::ui::{
        collections::{self, model::is_collection_member_visible},
        messages::UiMessage,
        shell_ui::UiShellMessage,
        tabs::{
            CollectionDetailLoadState, CollectionItemsState,
            CollectionRefreshState,
        },
    },
    state::State,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSummaryRow {
    pub title: String,
    pub description: String,
    pub media_scope: String,
    pub kind: String,
    pub source: String,
    pub visibility: String,
    pub presentation: String,
    pub status: String,
    pub artwork: String,
    pub theme: String,
    pub duplicate_policy: String,
    pub item_count: String,
    pub materialization: String,
    pub is_stale: bool,
}

pub fn collection_summary_row(
    summary: &CollectionSummary,
) -> CollectionSummaryRow {
    let materialization = materialization_label(summary);
    CollectionSummaryRow {
        title: summary.title.clone(),
        description: summary
            .description
            .clone()
            .unwrap_or_else(|| "No description provided".to_string()),
        media_scope: media_scope_label(&summary.media_scope),
        kind: kind_label(summary.kind).to_string(),
        source: source_label(summary.source).to_string(),
        visibility: visibility_label(summary.visibility).to_string(),
        presentation: presentation_label(summary.presentation).to_string(),
        status: status_label(summary),
        artwork: artwork_label(summary),
        theme: theme_label(summary),
        duplicate_policy: duplicate_policy_label(summary.duplicate_policy)
            .to_string(),
        item_count: item_count_label(summary.item_count),
        materialization,
        is_stale: is_materialization_stale(summary),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionItemAction {
    ViewMovie(MovieID),
    ViewSeries(SeriesID),
    ViewEpisode(EpisodeID),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionItemRow {
    pub item_key: CollectionMemberKey,
    pub media_id: MediaID,
    pub position: u32,
    pub title: String,
    pub subtitle: String,
    pub media_kind: String,
    pub availability: String,
    pub action: Option<CollectionItemAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionItemsViewModel {
    pub rows: Vec<CollectionItemRow>,
    pub loaded_count: usize,
    pub hidden_count: usize,
    pub total_count: u64,
    pub can_load_more: bool,
    pub status_summary: String,
    pub hidden_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionStatusSummary {
    pub source_summary: String,
    pub provenance_summary: String,
    pub rule_summary: String,
    pub materialization_summary: String,
    pub refresh_available: bool,
    pub refresh_label: Option<String>,
    pub refresh_error: Option<String>,
}

pub fn collection_item_rows(
    items: &[CollectionMember],
) -> Vec<CollectionItemRow> {
    let mut visible: Vec<_> = items
        .iter()
        .filter(|item| is_collection_member_visible(item))
        .collect();
    visible.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.item_key.cmp(&right.item_key))
    });

    visible
        .into_iter()
        .map(|item| collection_member_row(item))
        .collect()
}

fn collection_member_row(item: &CollectionMember) -> CollectionItemRow {
    CollectionItemRow {
        item_key: item.item_key.clone(),
        media_id: item.media_id,
        position: item.position,
        title: item.title.clone(),
        subtitle: item
            .subtitle
            .clone()
            .unwrap_or_else(|| media_kind_label(item.media_type).to_string()),
        media_kind: media_kind_label(item.media_type).to_string(),
        availability: availability_label(item.availability.status).to_string(),
        action: collection_item_action(item),
    }
}

pub fn collection_items_view_model(
    item_state: Option<&CollectionItemsState>,
    summary_item_count: u32,
) -> CollectionItemsViewModel {
    let items = item_state
        .map(|state| state.items.as_slice())
        .unwrap_or(&[]);
    let rows = collection_item_rows(items);
    let hidden_count = items
        .iter()
        .filter(|item| !is_collection_member_visible(item))
        .count();
    let loaded_count = items.len();
    let total_count = item_state
        .and_then(|state| state.page.as_ref().map(|page| page.total))
        .unwrap_or(summary_item_count as u64);
    let can_load_more = item_state.is_some_and(CollectionItemsState::has_more);
    let visible_count = rows.len() as u64;
    let status_summary = if loaded_count == 0 || visible_count == total_count {
        title_count(total_count)
    } else if visible_count < total_count {
        format!("Showing {visible_count} of {total_count} titles")
    } else {
        title_count(visible_count)
    };
    let hidden_summary = (hidden_count > 0).then(|| {
        format!(
            "{} unavailable or missing title{} not shown",
            hidden_count,
            if hidden_count == 1 { "" } else { "s" }
        )
    });

    CollectionItemsViewModel {
        rows,
        loaded_count,
        hidden_count,
        total_count,
        can_load_more,
        status_summary,
        hidden_summary,
    }
}

pub fn collection_status_summary(
    detail: &CollectionDetail,
    item_state: Option<&CollectionItemsState>,
    refresh_state: Option<&CollectionRefreshState>,
) -> CollectionStatusSummary {
    let summary = &detail.summary;
    let refresh_state = refresh_state.cloned().unwrap_or_default();
    let refresh_available = can_refresh_collection(detail);
    let refresh_label = refresh_available.then(|| match refresh_state {
        CollectionRefreshState::Idle => "Refresh collection".to_string(),
        CollectionRefreshState::Refreshing => "Refreshing…".to_string(),
        CollectionRefreshState::Error(_) => "Retry refresh".to_string(),
    });
    let refresh_error = match refresh_state {
        CollectionRefreshState::Error(message) => Some(message),
        CollectionRefreshState::Idle | CollectionRefreshState::Refreshing => {
            None
        }
    };
    let materialization = item_state
        .and_then(|state| state.materialization.as_ref())
        .unwrap_or(&summary.materialization);

    CollectionStatusSummary {
        source_summary: source_summary(summary),
        provenance_summary: provenance_summary(summary),
        rule_summary: rule_summary(summary, detail.rule.as_ref()),
        materialization_summary: materialization_summary(materialization),
        refresh_available,
        refresh_label,
        refresh_error,
    }
}

/// All collections.
pub fn view_collections(state: &State) -> Element<'_, UiMessage> {
    editor(state)
        .or_else(|| collections::ordered::picker_view(state))
        .unwrap_or_else(|| directory::view(state))
}

/// One collection, or that it is still on its way.
pub fn view_collection_detail(
    state: &State,
    collection_id: CollectionId,
) -> Element<'_, UiMessage> {
    if let Some(editor) = editor(state) {
        return editor;
    }
    let tab = collections::collections_tab(state);
    if let Some(order) = collections::ordered::detail_view(state, collection_id)
    {
        return order;
    }
    let found = tab.and_then(|tab| tab.detail_states.get(&collection_id));
    if let Some(CollectionDetailLoadState::Loaded(detail)) = found {
        return library::collection_detail_content(
            state,
            detail,
            tab.and_then(|tab| tab.item_states.get(&collection_id)),
            tab.and_then(|tab| tab.refresh_states.get(&collection_id)),
        );
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let below = match found {
        Some(CollectionDetailLoadState::Error(why)) => {
            let again = UiShellMessage::ViewCollection(collection_id);
            failed(kit, "The collection did not load", why.as_str()).action(
                action(kit, "Try again")
                    .id("collection-retry")
                    .on_press(again.into()),
            )
        }
        _ => {
            let words = "Its titles and pictures are on their way.";
            loading(kit, "Getting the collection", words)
        }
    };
    let title = tab
        .and_then(|tab| tab.summary(collection_id))
        .map_or("Collection", |summary| summary.title.as_str());
    column![statement(kit, title), below]
        .height(Length::Fill)
        .into()
}

/// What takes the place of the page: who can see a collection, or its
/// pictures.
fn editor(state: &State) -> Option<Element<'_, UiMessage>> {
    crate::domains::ui::sharing::editor_view(state)
        .or_else(|| crate::domains::ui::artwork::editor_view(state))
}

fn collection_item_action(
    item: &CollectionMember,
) -> Option<CollectionItemAction> {
    match item.media_id {
        MediaID::Movie(movie_id) => {
            Some(CollectionItemAction::ViewMovie(movie_id))
        }
        MediaID::Series(series_id) => {
            Some(CollectionItemAction::ViewSeries(series_id))
        }
        MediaID::Episode(episode_id) => {
            Some(CollectionItemAction::ViewEpisode(episode_id))
        }
        MediaID::Season(_) => None,
    }
}

fn availability_label(
    status: CollectionMemberAvailabilityStatus,
) -> &'static str {
    match status {
        CollectionMemberAvailabilityStatus::Available => "Available",
        CollectionMemberAvailabilityStatus::Pending => "Pending availability",
        CollectionMemberAvailabilityStatus::Missing => "Missing",
        CollectionMemberAvailabilityStatus::Unavailable => "Unavailable",
        CollectionMemberAvailabilityStatus::Tombstoned => "Tombstoned",
        CollectionMemberAvailabilityStatus::Archived => "Archived",
    }
}

fn source_summary(summary: &CollectionSummary) -> String {
    let source = match summary.source {
        CollectionSource::Manual => "Manual collection",
        CollectionSource::DynamicRule => "Dynamic rule collection",
        CollectionSource::Tmdb => "TMDB-backed collection",
        CollectionSource::System => "System collection",
        CollectionSource::Imported => "Imported collection",
    };
    format!(
        "{source} · {} · {} · {}",
        kind_label(summary.kind),
        visibility_label(summary.visibility),
        presentation_label(summary.presentation)
    )
}

fn provenance_summary(summary: &CollectionSummary) -> String {
    let provenance = &summary.provenance;
    let mut parts =
        vec![format!("Source: {}", source_label(provenance.source))];
    if let Some(imported_from) = provenance.imported_from.as_deref() {
        parts.push(format!("Imported from {imported_from}"));
    }
    if let Some(external_id) = provenance.external_id.as_deref() {
        parts.push(format!("External id {external_id}"));
    }
    if let Some(generated_by) = provenance.generated_by.as_deref() {
        parts.push(format!("Generated by {generated_by}"));
    }
    if let Some(rule_hash) = provenance.rule_hash.as_deref() {
        parts.push(format!("Rule hash {rule_hash}"));
    }
    if let Some(last_refreshed_at) = provenance.last_refreshed_at {
        parts.push(format!(
            "Last refreshed {}",
            format_datetime(last_refreshed_at)
        ));
    }
    parts.join(" · ")
}

fn rule_summary(
    summary: &CollectionSummary,
    rule: Option<&DynamicCollectionRule>,
) -> String {
    rule.map(|rule| {
        format!(
            "Schema v{} · {} · {} · {}",
            rule.schema_version,
            predicate_summary(&rule.predicate),
            sort_policy_summary(&rule.sort),
            limit_policy_summary(&rule.limit)
        )
    })
    .unwrap_or_else(|| {
        if collections::is_manual_collection(summary) {
            "No dynamic rule attached; membership is managed manually"
                .to_string()
        } else {
            "No dynamic rule attached; membership is read-only here".to_string()
        }
    })
}

fn materialization_summary(
    materialization: &ferrex_core::api::types::collections::CollectionMaterializationStatus,
) -> String {
    let mut parts = vec![format!(
        "{} · {}",
        materialization_state_label(materialization.state),
        item_count_label(materialization.item_count)
    )];
    if let Some(generated_at) = materialization.generated_at {
        parts.push(format!("Evaluated at {}", format_datetime(generated_at)));
    }
    if let Some(expires_at) = materialization.expires_at {
        parts.push(format!("Expires {}", format_datetime(expires_at)));
    }
    if let Some(rule_hash) = materialization.rule_hash.as_deref() {
        parts.push(format!("Rule hash {rule_hash}"));
    }
    if let Some(last_error) = materialization.last_error.as_deref() {
        parts.push(format!("Error: {last_error}"));
    }
    if materialization
        .expires_at
        .is_some_and(|expires_at| expires_at < Utc::now())
        && !matches!(
            materialization.state,
            CollectionMaterializationState::Stale
        )
    {
        parts.push("stale".to_string());
    }
    parts.join(" · ")
}

fn materialization_state_label(
    state: CollectionMaterializationState,
) -> &'static str {
    match state {
        CollectionMaterializationState::NotMaterialized => "Not materialized",
        CollectionMaterializationState::Pending => "Pending",
        CollectionMaterializationState::Refreshing => "Refreshing",
        CollectionMaterializationState::Ready => "Ready",
        CollectionMaterializationState::Stale => "Stale",
        CollectionMaterializationState::Failed => "Failed",
    }
}

fn predicate_summary(predicate: &CollectionRulePredicate) -> String {
    match predicate {
        CollectionRulePredicate::All { clauses } if clauses.is_empty() => {
            "all items".to_string()
        }
        CollectionRulePredicate::All { clauses } => {
            format!(
                "all of {} condition{}",
                clauses.len(),
                plural(clauses.len())
            )
        }
        CollectionRulePredicate::Any { clauses } => {
            format!(
                "any of {} condition{}",
                clauses.len(),
                plural(clauses.len())
            )
        }
        CollectionRulePredicate::Not { clause } => {
            format!("not ({})", predicate_summary(clause))
        }
        CollectionRulePredicate::Field {
            field,
            operator,
            value,
        } => format!(
            "{} {} {}",
            rule_field_label(*field),
            rule_operator_label(*operator),
            rule_value_label(value)
        ),
    }
}

fn sort_policy_summary(sort: &CollectionSortPolicy) -> String {
    if sort.keys.is_empty() {
        return "default stable order".to_string();
    }

    sort.keys
        .iter()
        .map(sort_key_summary)
        .collect::<Vec<_>>()
        .join(", ")
}

fn sort_key_summary(key: &CollectionSortKey) -> String {
    let direction = match key.direction {
        CollectionSortDirection::Asc => "ascending",
        CollectionSortDirection::Desc => "descending",
    };
    format!("{:?} {direction}", key.field)
}

fn limit_policy_summary(limit: &CollectionLimitPolicy) -> String {
    let mut parts = Vec::new();
    if let Some(max_items) = limit.max_items {
        parts.push(format!("max {max_items}"));
    }
    if let Some(per_media_type) = limit.per_media_type {
        parts.push(format!("{per_media_type} per media type"));
    }
    parts.push(match limit.window {
        CollectionLimitWindow::All => "all window".to_string(),
        CollectionLimitWindow::Newest => "newest window".to_string(),
        CollectionLimitWindow::Oldest => "oldest window".to_string(),
        CollectionLimitWindow::RecentlyAdded => {
            "recently added window".to_string()
        }
        CollectionLimitWindow::RecentlyReleased => {
            "recently released window".to_string()
        }
        CollectionLimitWindow::RecentlyUpdated => {
            "recently updated window".to_string()
        }
    });
    parts.join(" · ")
}

fn rule_field_label(field: CollectionRuleField) -> &'static str {
    match field {
        CollectionRuleField::MediaType => "media type",
        CollectionRuleField::LibraryId => "library",
        CollectionRuleField::Title => "title",
        CollectionRuleField::SortTitle => "sort title",
        CollectionRuleField::Overview => "overview",
        CollectionRuleField::SearchText => "search text",
        CollectionRuleField::Genre => "genre",
        CollectionRuleField::Keyword => "keyword",
        CollectionRuleField::Person => "person",
        CollectionRuleField::ReleaseYear => "release year",
        CollectionRuleField::ReleaseDate => "release date",
        CollectionRuleField::AddedAt => "added date",
        CollectionRuleField::DiscoveredAt => "discovered date",
        CollectionRuleField::CreatedAt => "created date",
        CollectionRuleField::UpdatedAt => "updated date",
        CollectionRuleField::RuntimeMinutes => "runtime",
        CollectionRuleField::AudienceRating => "audience rating",
        CollectionRuleField::CriticRating => "critic rating",
        CollectionRuleField::UserRating => "user rating",
        CollectionRuleField::Rating => "rating",
        CollectionRuleField::Popularity => "popularity",
        CollectionRuleField::ContentRating => "content rating",
        CollectionRuleField::WatchStatus => "watch status",
        CollectionRuleField::WatchProgress => "watch progress",
        CollectionRuleField::Availability => "availability",
        CollectionRuleField::TmdbId => "TMDB id",
        CollectionRuleField::ActorName => "actor",
        CollectionRuleField::DirectorName => "director",
        CollectionRuleField::FileSizeBytes => "file size",
        CollectionRuleField::BitrateKbps => "bitrate",
        CollectionRuleField::ResolutionWidth => "resolution width",
        CollectionRuleField::ResolutionHeight => "resolution height",
        CollectionRuleField::VideoCodec => "video codec",
        CollectionRuleField::AudioCodec => "audio codec",
        CollectionRuleField::AudioChannelCount => "audio channels",
        CollectionRuleField::SubtitleLanguage => "subtitle language",
        CollectionRuleField::HasSubtitles => "has subtitles",
    }
}

fn rule_operator_label(operator: CollectionRuleOperator) -> &'static str {
    match operator {
        CollectionRuleOperator::Equals => "equals",
        CollectionRuleOperator::NotEquals => "does not equal",
        CollectionRuleOperator::Contains => "contains",
        CollectionRuleOperator::StartsWith => "starts with",
        CollectionRuleOperator::In => "is in",
        CollectionRuleOperator::NotIn => "is not in",
        CollectionRuleOperator::ContainsAny => "contains any of",
        CollectionRuleOperator::ContainsAll => "contains all of",
        CollectionRuleOperator::GreaterThan => "is greater than",
        CollectionRuleOperator::GreaterThanOrEqual => "is at least",
        CollectionRuleOperator::LessThan => "is less than",
        CollectionRuleOperator::LessThanOrEqual => "is at most",
        CollectionRuleOperator::Between => "is between",
        CollectionRuleOperator::Exists => "exists",
    }
}

fn rule_value_label(value: &CollectionRuleValue) -> String {
    match value {
        CollectionRuleValue::String(value) => value.clone(),
        CollectionRuleValue::Strings(values) => values.join(", "),
        CollectionRuleValue::Integer(value) => value.to_string(),
        CollectionRuleValue::Integers(values) => values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        CollectionRuleValue::Decimal(value) => value.clone(),
        CollectionRuleValue::Decimals(values) => values.join(", "),
        CollectionRuleValue::Boolean(value) => value.to_string(),
        CollectionRuleValue::Date(value) => value.clone(),
        CollectionRuleValue::Dates(values) => values.join(", "),
        CollectionRuleValue::Uuid(value) => value.to_string(),
        CollectionRuleValue::Uuids(values) => values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        CollectionRuleValue::MediaType(kind) => {
            media_kind_label(*kind).to_string()
        }
        CollectionRuleValue::MediaTypes(kinds) => kinds
            .iter()
            .map(|kind| media_kind_label(*kind))
            .collect::<Vec<_>>()
            .join(", "),
        CollectionRuleValue::Availability(status) => {
            availability_label(*status).to_string()
        }
        CollectionRuleValue::Person(person) => person_rule_value_label(person),
        CollectionRuleValue::WatchStatus(value) => {
            let statuses = value
                .statuses
                .iter()
                .map(|status| format!("{status:?}").to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} for user {}", statuses, value.user_id)
        }
        CollectionRuleValue::WatchProgress(value) => {
            match (value.min_percent, value.max_percent) {
                (Some(min), Some(max)) => {
                    format!("{min}% to {max}% for user {}", value.user_id)
                }
                (Some(min), None) => {
                    format!("at least {min}% for user {}", value.user_id)
                }
                (None, Some(max)) => {
                    format!("at most {max}% for user {}", value.user_id)
                }
                (None, None) => {
                    format!("any progress for user {}", value.user_id)
                }
            }
        }
    }
}

fn person_rule_value_label(
    value: &ferrex_core::api::types::collections::CollectionPersonRuleValue,
) -> String {
    let role = format!("{:?}", value.role).to_ascii_lowercase();
    match (value.name.as_deref(), value.tmdb_id) {
        (Some(name), Some(tmdb_id)) => {
            format!("{role} {name} (TMDB {tmdb_id})")
        }
        (Some(name), None) => format!("{role} {name}"),
        (None, Some(tmdb_id)) => format!("{role} TMDB {tmdb_id}"),
        (None, None) => role,
    }
}

fn can_refresh_collection(detail: &CollectionDetail) -> bool {
    detail.rule.is_some()
        && (matches!(
            detail.summary.kind,
            CollectionKind::DynamicRule | CollectionKind::System
        ) || matches!(
            detail.summary.source,
            CollectionSource::DynamicRule | CollectionSource::System
        ))
}

fn shelf_placements_summary(placements: &[ShelfPlacement]) -> String {
    if placements.is_empty() {
        return "No shelf placements".to_string();
    }

    placements
        .iter()
        .map(|placement| {
            format!(
                "{:?}/{} at #{}{}",
                placement.surface,
                placement.shelf_key,
                placement.position,
                if placement.pinned { " pinned" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_datetime(value: DateTime<Utc>) -> String {
    value.format("%b %d, %Y %H:%M UTC").to_string()
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn title_count(count: u64) -> String {
    match count {
        1 => "1 title".to_owned(),
        _ => format!("{count} titles"),
    }
}

fn item_count_label(count: u32) -> String {
    item_count_label_u64(count as u64)
}

fn item_count_label_u64(count: u64) -> String {
    format!("{count} item{}", if count == 1 { "" } else { "s" })
}

fn status_label(summary: &CollectionSummary) -> String {
    if summary.timestamps.archived_at.is_some() {
        "Archived".to_string()
    } else if matches!(
        summary.materialization.state,
        CollectionMaterializationState::Failed
    ) {
        "Needs attention".to_string()
    } else {
        "Active".to_string()
    }
}

fn materialization_label(summary: &CollectionSummary) -> String {
    let state = match summary.materialization.state {
        CollectionMaterializationState::NotMaterialized => "Not materialized",
        CollectionMaterializationState::Pending => "Materialization pending",
        CollectionMaterializationState::Refreshing => {
            "Refreshing materialization"
        }
        CollectionMaterializationState::Ready => "Materialized",
        CollectionMaterializationState::Stale => "Materialization stale",
        CollectionMaterializationState::Failed => "Materialization failed",
    };
    let mut label = format!(
        "{state} · {}",
        item_count_label(summary.materialization.item_count)
    );
    if let Some(error) = &summary.materialization.last_error {
        label.push_str(" · ");
        label.push_str(error);
    }
    if is_materialization_stale(summary)
        && !matches!(
            summary.materialization.state,
            CollectionMaterializationState::Stale
        )
    {
        label.push_str(" · stale");
    }
    label
}

fn is_materialization_stale(summary: &CollectionSummary) -> bool {
    matches!(
        summary.materialization.state,
        CollectionMaterializationState::Stale
            | CollectionMaterializationState::Failed
    ) || summary
        .materialization
        .expires_at
        .is_some_and(|expires_at| expires_at < Utc::now())
}

fn artwork_label(summary: &CollectionSummary) -> String {
    if summary.artwork.poster_iid.is_some() {
        "Poster artwork".to_string()
    } else if summary.artwork.backdrop_iid.is_some() {
        "Backdrop artwork".to_string()
    } else if summary.artwork.thumbnail_iid.is_some() {
        "Thumbnail artwork".to_string()
    } else if summary.artwork.provider_image_path.is_some() {
        "Provider artwork".to_string()
    } else {
        match summary.artwork.source {
            ferrex_core::api::types::collections::CollectionArtworkSource::None => {
                "No artwork".to_string()
            }
            source => format!("{:?} artwork", source),
        }
    }
}

fn theme_label(summary: &CollectionSummary) -> String {
    summary
        .theme
        .primary_color_hex
        .as_deref()
        .or(summary.theme.secondary_color_hex.as_deref())
        .or(summary.artwork.accent_color_hex.as_deref())
        .map(|color| format!("Theme {color}"))
        .or_else(|| {
            summary
                .theme
                .icon
                .as_ref()
                .map(|icon| format!("Icon {icon}"))
        })
        .unwrap_or_else(|| "Default theme".to_string())
}

fn media_scope_label(scope: &CollectionMediaScope) -> String {
    match scope {
        CollectionMediaScope::All => "All media".to_string(),
        CollectionMediaScope::Types { media_types } => {
            if media_types.is_empty() {
                "All media types".to_string()
            } else {
                format!(
                    "{} only",
                    media_types
                        .iter()
                        .map(|kind| media_kind_label(*kind))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        CollectionMediaScope::Library {
            library_id,
            media_types,
        } => {
            let types = if media_types.is_empty() {
                "all media".to_string()
            } else {
                media_types
                    .iter()
                    .map(|kind| media_kind_label(*kind))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("Library {library_id} · {types}")
        }
        CollectionMediaScope::ExplicitItems { item_keys } => {
            format!(
                "{} explicit item{}",
                item_keys.len(),
                if item_keys.len() == 1 { "" } else { "s" }
            )
        }
    }
}

fn media_kind_label(kind: CollectionMediaKind) -> &'static str {
    match kind {
        CollectionMediaKind::Movie => "Movies",
        CollectionMediaKind::Series => "Series",
        CollectionMediaKind::Season => "Seasons",
        CollectionMediaKind::Episode => "Episodes",
    }
}

fn kind_label(kind: CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Manual => "Manual",
        CollectionKind::DynamicRule => "Dynamic",
        CollectionKind::TmdbList => "TMDB list",
        CollectionKind::TmdbCollection => "TMDB collection",
        CollectionKind::System => "System",
    }
}

fn source_label(source: CollectionSource) -> &'static str {
    match source {
        CollectionSource::Manual => "Manual source",
        CollectionSource::DynamicRule => "Rule source",
        CollectionSource::Tmdb => "TMDB source",
        CollectionSource::System => "System source",
        CollectionSource::Imported => "Imported source",
    }
}

fn visibility_label(visibility: CollectionVisibility) -> &'static str {
    match visibility {
        CollectionVisibility::Private => "Private",
        CollectionVisibility::Shared => "Shared",
        CollectionVisibility::Public => "Public",
        CollectionVisibility::System => "System visible",
    }
}

fn presentation_label(
    presentation: CollectionPresentationMode,
) -> &'static str {
    match presentation {
        CollectionPresentationMode::Shelf => "Shelf presentation",
        CollectionPresentationMode::Grid => "Grid presentation",
        CollectionPresentationMode::List => "List presentation",
        CollectionPresentationMode::Playlist => "Playlist presentation",
        CollectionPresentationMode::Hero => "Hero presentation",
        CollectionPresentationMode::Hidden => "Hidden presentation",
    }
}

fn duplicate_policy_label(policy: CollectionDuplicatePolicy) -> &'static str {
    match policy {
        CollectionDuplicatePolicy::KeepAll => "Keeps duplicates",
        CollectionDuplicatePolicy::DeduplicateMedia => "Dedupes media",
        CollectionDuplicatePolicy::DeduplicateLogical => {
            "Dedupes logical items"
        }
        CollectionDuplicatePolicy::RejectDuplicates => "Rejects duplicates",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use ferrex_core::api::types::collections::{
        CollectionArtwork, CollectionIdentity, CollectionMaterializationStatus,
        CollectionOwner, CollectionProvenance, CollectionScope,
        CollectionTimestamps, CollectionVersion,
    };
    use uuid::Uuid;

    fn summary() -> CollectionSummary {
        let id = ferrex_core::api::types::collections::CollectionId(
            Uuid::from_u128(0x64700000000000000000000000000001),
        );
        CollectionSummary {
            identity: CollectionIdentity::for_id(id),
            title: "Weekend Queue".to_string(),
            description: Some("Movies for Friday night".to_string()),
            kind: CollectionKind::DynamicRule,
            source: CollectionSource::Tmdb,
            owner: CollectionOwner::default(),
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Shared,
            presentation: CollectionPresentationMode::Grid,
            media_scope: CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Movie],
            },
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateLogical,
            artwork: CollectionArtwork {
                accent_color_hex: Some("#335577".to_string()),
                ..CollectionArtwork::default()
            },
            theme: ferrex_core::api::types::collections::CollectionTheme {
                primary_color_hex: Some("#112233".to_string()),
                ..Default::default()
            },
            provenance: CollectionProvenance::default(),
            version: CollectionVersion::default(),
            timestamps: CollectionTimestamps {
                created_at: Utc::now() - Duration::days(2),
                updated_at: Utc::now(),
                archived_at: None,
            },
            item_count: 7,
            materialization: CollectionMaterializationStatus {
                state: CollectionMaterializationState::Stale,
                item_count: 7,
                ..CollectionMaterializationStatus::default()
            },
        }
    }

    #[test]
    fn collection_summary_row_surfaces_listing_badges_and_status() {
        let row = collection_summary_row(&summary());

        assert_eq!(row.title, "Weekend Queue");
        assert_eq!(row.description, "Movies for Friday night");
        assert_eq!(row.kind, "Dynamic");
        assert_eq!(row.source, "TMDB source");
        assert_eq!(row.visibility, "Shared");
        assert_eq!(row.media_scope, "Movies only");
        assert_eq!(row.item_count, "7 items");
        assert_eq!(row.theme, "Theme #112233");
        assert!(row.materialization.contains("Materialization stale"));
        assert!(row.is_stale);
    }
}
