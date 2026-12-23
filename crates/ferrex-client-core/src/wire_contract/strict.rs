//! The strict-path table: every path where an unknown key or variant from a
//! newer server fails a decode, or changes what it yields, with why it is
//! strict and what the host does then (refutation B1, B2).
//!
//! Tolerance never loosens what the server accepts: every landing deploys the
//! server. The rule is per path. A path whose type the server also
//! deserialises there (from a request body, its database or its own bytes)
//! stays as strict as the server needs it, and is [`Class::Shared`]. A path
//! only responses carry is strict only where the Android client it replaces
//! is strict today ([`Class::ResponseOnly`]), and may tolerate more
//! ([`Class::Tolerated`]) even when its element type is one the server reads
//! elsewhere, as `SortBy` in the capabilities' `supported_sorts` is. Where
//! this crate tolerates more than serde would, the tolerance lives in its own
//! decode (a pre-pass over the JSON, before the server's type reads it), never
//! in ferrex-api-types, whose Deserialize impls the server and the desktop
//! player share: the type itself stays as strict as it was.
use super::shape::{Outcome, Probe};
use std::collections::BTreeSet;

/// Why a path is strict.
pub(crate) enum Class {
    /// The server deserialises this type too, as named.
    Shared(&'static str),
    /// Only responses carry it; the reason it stays strict anyway.
    ResponseOnly(&'static str),
    /// A path only responses carry, where the decode tolerates the unknown
    /// on purpose and yields something else, as described. Its element type
    /// may be one the server deserialises on another path: the tolerance is a
    /// pre-pass in this crate's decode, so that type's Deserialize is
    /// unchanged.
    Tolerated(&'static str),
}

pub(crate) struct Strict {
    pub root: &'static str,
    pub path: &'static str,
    pub probe: Probe,
    pub outcome: Outcome,
    pub class: Class,
    /// What the host does when this path refuses or changes the decode.
    pub fallback: &'static str,
}

const HOME_FAILS: &str = "Malformed: Home shows its error state until the user reloads, as Android's failed Home read does";
const CHANNELS_READ_ONLY: &str = "Home stays readable; the saved Channels selection reads as Unsupported and must not be edited";
const MEDIA_ID: Class = Class::Shared(
    "MediaID: request bodies carry it (ResolveMediaCardsRequest.media_ids, collection members)",
);
const ENROLLMENT: Class = Class::Shared(
    "HomeSuggestionEnrollment: the server reads it back from its database (repositories/home.rs)",
);
const KIND: Class = Class::ResponseOnly(
    "Android's HomeRowKind enum is strict; the server sends a new kind only on a read that negotiates it, as it does Channels",
);

const STAMP: Class = Class::Shared(
    "AllLibraryIndexStamp is deny_unknown_fields: the next request's `expected` (AllLibraryIndicesRequest, ResolveMediaCardsRequest)",
);
const NORMALIZED_QUERY: Class = Class::Shared(
    "CollectionBrowseQuery refuses an unknown key at any depth: it is the query of the collection-authoring request bodies",
);
const OBSERVATION: Class = Class::Shared(
    "BrowseCollectionObservation is deny_unknown_fields: `expected_observation` of Create/UpdateBrowseCollectionRequest",
);
const AUTHORITY: Class = Class::Shared(
    "CollectionAuthoringAuthority is deny_unknown_fields: inside the same observation request field",
);

const INDEX_UNAVAILABLE: &str = "Malformed: the index is unavailable and sorting falls back to disabled (iOS LibraryCatalogModels.swift); Android's lenient stamp read goes away when it switches (verdict)";

const fn channel_art_probe(path: &'static str, probe: Probe) -> Strict {
    Strict {
        root: "home_sources",
        path,
        probe,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "Home drops an unsupported channel artwork override without changing its placement",
        ),
        fallback: "use programme art or the channel placeholder",
    }
}

const PLAYS_ORIGINAL: &str =
    "The original plays, as it does without an answer.";
const SUBTITLE_CHOICE: Class = Class::Shared(
    "SubtitleChoice: the next request names the viewer's choice by it.",
);

pub(crate) const TABLE: &[Strict] = &[
    Strict {
        root: "playback",
        path: "$.data.method",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Method: a request lists by it what did not play (Attempt).",
        ),
        fallback: PLAYS_ORIGINAL,
    },
    Strict {
        root: "playback",
        path: "$.data.subtitle",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: SUBTITLE_CHOICE,
        fallback: PLAYS_ORIGINAL,
    },
    Strict {
        root: "playback",
        path: "$.data.subtitles[].choice",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: SUBTITLE_CHOICE,
        fallback: PLAYS_ORIGINAL,
    },
    Strict {
        root: "playback",
        path: "$.data.subtitles[].delivery",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "Subtitles that come in a way this app does not know are left out.",
        ),
        fallback: "The menu does not offer them.",
    },
    Strict {
        root: "playback",
        path: "$.data.subtitles[].delivery<file>.format",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "A subtitle file of a kind this app does not know is left out.",
        ),
        fallback: "The menu does not offer it.",
    },
    Strict {
        root: "catalog_directory",
        path: "$.data.value.libraries[].family",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "A library family controls import and admission rules.",
        ),
        fallback: "Hide the directory until compatible software is available.",
    },
    Strict {
        root: "catalog_page",
        path: "$.data.value.entries[].target",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("ItemRef is used in detail and open requests."),
        fallback: "Discard the page and cursor.",
    },
    Strict {
        root: "catalog_page",
        path: "$.data.value.next",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "A cursor is echoed by the next bounded page request.",
        ),
        fallback: "Restart the snapshot.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Manifest defines the edition revision and permitted resources.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest.target",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "ItemRef identifies the authorized play or read target.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest.kind",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "A manifest kind determines which presentations are permitted.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest.content",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "The rendition must name a supported resource type.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest.parts[]",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "A part binds an asset revision and an optional cue interval.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.manifest.parts[].extent",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "An extent controls the conversion to the source clock.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.delivery",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "The selected transport determines the credentials used to acquire bytes.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.presentation",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared("The requested output must be understood."),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.position.bookmark",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("Bookmark is echoed in a position command."),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.position.bookmark.target",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The item reference is part of a position command.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.position.bookmark.location",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Locator selects a position space in a position command.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "catalog_open",
        path: "$.data.value.position.bookmark.location<time>",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Timed coordinates are persisted as part of the position command.",
        ),
        fallback: "Refuse the plan before resolving any resource.",
    },
    Strict {
        root: "admin_scans",
        path: "$.data.runs[].mode",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared("Mode determines how to address a scan command"),
        fallback: "Do not issue a command for an unsupported mode",
    },
    Strict {
        root: "admin_scans",
        path: "$.data.runs[].status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Only known lifecycle states can be controlled",
        ),
        fallback: "Refresh the active run list before taking action",
    },
    Strict {
        root: "admin_security",
        path: "$.data",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Settings are replaced as a whole and an unknown field cannot be preserved",
        ),
        fallback: "Keep security edits unavailable for a newer policy",
    },
    Strict {
        root: "admin_security",
        path: "$.data.admin_password_policy",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Settings are replaced as a whole and an unknown field cannot be preserved",
        ),
        fallback: "Keep security edits unavailable for a newer policy",
    },
    Strict {
        root: "admin_security",
        path: "$.data.user_password_policy",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Settings are replaced as a whole and an unknown field cannot be preserved",
        ),
        fallback: "Keep security edits unavailable for a newer policy",
    },
    Strict {
        root: "admin_security",
        path: "$.data.pin_policy",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Settings are replaced as a whole and an unknown field cannot be preserved",
        ),
        fallback: "Keep security edits unavailable for a newer policy",
    },
    Strict {
        root: "admin_security",
        path: "$.data.device_trust_policy",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Settings are replaced as a whole and an unknown field cannot be preserved",
        ),
        fallback: "Keep security edits unavailable for a newer policy",
    },
    Strict {
        root: "admin_libraries",
        path: "$.data[].library_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Library kind is part of library creation and immutable on edit",
        ),
        fallback: "Do not offer editing for an unsupported library kind",
    },
    Strict {
        root: "account_preferences",
        path: "$.data.subtitle_mode",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Shared subtitle policy also selects playback tracks",
        ),
        fallback: "Disable subtitle changes for this read",
    },
    Strict {
        root: "account_devices",
        path: "$.data[].platform",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Reported platform is a closed device field",
        ),
        fallback: "Do not offer a device action until refreshed",
    },
    Strict {
        root: "account_devices",
        path: "$.data[].status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "An unknown registration status cannot prove the device is active",
        ),
        fallback: "Do not offer a device action until refreshed",
    },
    Strict {
        root: "series_reference",
        path: "$.data.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "MediaReferenceAuthority also binds the next request",
        ),
        fallback: "Keep Follow unavailable and offer Retry",
    },
    Strict {
        root: "series_reference",
        path: "$.data.items[].reference",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Externally tagged Media must have exactly one variant",
        ),
        fallback: "Keep Follow unavailable and offer Retry",
    },
    Strict {
        root: "channel_preview",
        path: "$.data.request",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("A confirmed request is the original typed input"),
        fallback: "Require a fresh preview",
    },
    Strict {
        root: "channel_preview",
        path: "$.data.entries[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Require a fresh preview",
    },
    Strict {
        root: "channel_preview",
        path: "$.data.entries[].source_media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Require a fresh preview",
    },
    Strict {
        root: "series_reference",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Do not submit a follow command for an unknown kind",
    },
    Strict {
        root: "channel_forecast",
        path: "$.data.turns[].progress_policy",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared("Defines channel and ordinary watch behavior"),
        fallback: "Do not offer an unrecognized programme",
    },
    Strict {
        root: "channel_forecast",
        path: "$.data.turns[].items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Skip navigation until a current forecast is available",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.repeat[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.personal_channels.source_orders[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.personal_channels.collection_processing[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.personal_channels.progress_policies[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.personal_channels.independent_start[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "channel_capabilities",
        path: "$.data.personal_channels.caught_up[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "The policy must be one understood by both server and client",
        ),
        fallback: "Leave channels unavailable until capability negotiation succeeds",
    },
    Strict {
        root: "movie_reference",
        path: "$.data.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "MediaReferenceAuthority also binds the next request",
        ),
        fallback: "Keep the detail unavailable and offer Retry",
    },
    Strict {
        root: "movie_reference",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "An unknown ID cannot establish absence",
    },
    Strict {
        root: "movie_reference",
        path: "$.data.items[].reference",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Externally tagged Media must have exactly one variant",
        ),
        fallback: "Keep the detail unavailable and offer Retry",
    },
    Strict {
        root: "collection_preview",
        path: "$.data.normalized_query",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionBrowseQuery rejects extra request fields",
        ),
        fallback: "Keep viewing the library. Do not offer a save for a query that cannot be compared exactly.",
    },
    Strict {
        root: "collection_preview",
        path: "$.data.observation",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "BrowseCollectionObservation is submitted verbatim as expected_observation",
        ),
        fallback: "Require a supported preview before preparing any write.",
    },
    Strict {
        root: "collection_preview",
        path: "$.data.observation.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionAuthoringAuthority is also part of the write precondition",
        ),
        fallback: "Reject the entire preview if its grant cannot be understood.",
    },
    Strict {
        root: "collection_preview",
        path: "$.data.sample[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "A sample containing unknown media cannot prove this ordered query.",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.state.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Authority also supplied in every expected observation",
        ),
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.observation",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionEditObservation is the complete expected observation in a Save request",
        ),
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.observation.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Authority also supplied in every expected observation",
        ),
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.state.duplicate_policy",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionDuplicatePolicy also selects the rule in a Save request",
        ),
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_edits",
        path: "$.data.items[].availability",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "An unknown availability level is unsafe to display or edit",
        ),
        fallback: "Do not offer Save until a compatible edit base is loaded",
    },
    Strict {
        root: "collection_items",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Keep the collection unavailable until a complete reload",
    },
    Strict {
        root: "collection_items",
        path: "$.data.items[].media_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionMediaKind is part of the persisted rule and scope",
        ),
        fallback: "Keep the collection unavailable until a complete reload",
    },
    Strict {
        root: "collection_items",
        path: "$.data.items[].availability.status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "CollectionMemberAvailabilityStatus is a request filter",
        ),
        fallback: "Keep the collection unavailable until a complete reload",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].kind",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].source",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].owner.owner_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].scope",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].visibility",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].presentation",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "collections",
        path: "$.data.collections[].duplicate_policy",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Collection metadata read by the server from stored definitions",
        ),
        fallback: "Discard the directory without offering any edit targets",
    },
    Strict {
        root: "discover",
        path: "$.data.status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Unknown proposal status cannot prove terminal success",
        ),
        fallback: "Discard the proposal and require another explicit Discover action",
    },
    Strict {
        root: "discover",
        path: "$.data.proposal.request",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("DiscoveryRequest is also the start request"),
        fallback: "Discard the proposal and require another explicit Discover action",
    },
    Strict {
        root: "discover",
        path: "$.data.proposal.choices[].card.media",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Externally tagged Media requires a single variant",
        ),
        fallback: "Discard the proposal and require another explicit Discover action",
    },
    Strict {
        root: "discover",
        path: "$.data.proposal.choices[].card.media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Discard the proposal and require another explicit Discover action",
    },
    Strict {
        root: "discover",
        path: "$.data.proposal.choices[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Discard the proposal and require another explicit Discover action",
    },
    Strict {
        root: "search",
        path: "$.data.group_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "GlobalSearchGroupType also selects the requested tab",
        ),
        fallback: "Discard the page and let the user restart Search",
    },
    Strict {
        root: "search",
        path: "$.data.groups[].card.media",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("Externally tagged Media requires one variant"),
        fallback: "Discard the page and let the user restart Search",
    },
    Strict {
        root: "search",
        path: "$.data.groups[].card.media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Discard the page and let the user restart Search",
    },
    Strict {
        root: "search",
        path: "$.data.groups[].episodes[].card.media",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared("Externally tagged Media requires one variant"),
        fallback: "Discard the page and let the user restart Search",
    },
    Strict {
        root: "search",
        path: "$.data.groups[].episodes[].card.media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Discard the page and let the user restart Search",
    },
    Strict {
        root: "search",
        path: "$.data.groups[].episodes[].matched.field",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "Unknown search fields contribute to Other only",
        ),
        fallback: "Display the child without title highlights",
    },
    Strict {
        root: "media_references",
        path: "$.data.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "MediaReferenceAuthority also binds the next request",
        ),
        fallback: "Keep navigation pending and offer Retry",
    },
    Strict {
        root: "media_references",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: "Never treat an unknown identity as missing",
    },
    Strict {
        root: "media_references",
        path: "$.data.items[].reference",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::Shared(
            "Externally tagged Media must have exactly one variant",
        ),
        fallback: "Keep navigation pending and offer Retry",
    },
    Strict {
        root: "catalog_index",
        path: "$.data.stamp",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: STAMP,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index",
        path: "$.data.normalized_query",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: NORMALIZED_QUERY,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index",
        path: "$.data.observation",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: OBSERVATION,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index",
        path: "$.data.observation.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: AUTHORITY,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_library",
        path: "$.data.stamp",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: STAMP,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_library",
        path: "$.data.normalized_query",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: NORMALIZED_QUERY,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_library",
        path: "$.data.observation",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: OBSERVATION,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_library",
        path: "$.data.observation.authority",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: AUTHORITY,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_library",
        path: "$.data.items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: INDEX_UNAVAILABLE,
    },
    Strict {
        root: "catalog_index_capabilities",
        path: "$.data.supported_sorts[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "an unknown sort is dropped, as Android's LibraryIndexCapabilities keeps only the BrowseSortField names it knows: SortBy is closed and request bodies share it, so failing the read would disable sorting on every installed client (refutation B1)",
        ),
        fallback: "that sort is not offered",
    },
    Strict {
        root: "catalog_index_capabilities",
        path: "$.data.supported_filter_modes[]",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "an unknown filter mode is dropped, as Android keeps only the BrowseFilterField names it knows",
        ),
        fallback: "a query that needs that filter mode is not offered",
    },
    Strict {
        root: "home_capabilities",
        path: "$.data.home.row_sources.channels",
        probe: Probe::UnknownKey,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "Android drops a channels descriptor it cannot read strictly (HomeRowSourcesSerializer)",
        ),
        fallback: "the legacy Home read is chosen",
    },
    Strict {
        root: "home_sources",
        path: "$.data.catalog_status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Android's HomeCatalogStatus enum is strict",
        ),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.channel_slots[].kind",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "the channel kind selects the playback and detail routes and must agree with the summary",
        ),
        fallback: HOME_FAILS,
    },
    channel_art_probe(
        "$.data.channel_slots[].poster.origin",
        Probe::UnknownVariant,
    ),
    channel_art_probe(
        "$.data.channel_slots[].poster.image_source",
        Probe::UnknownVariant,
    ),
    channel_art_probe(
        "$.data.channel_slots[].poster.image_source<catalog>.category",
        Probe::UnknownVariant,
    ),
    channel_art_probe("$.data.channel_slots[].poster.crop", Probe::UnknownKey),
    channel_art_probe(
        "$.data.channel_slots[].backdrop.origin",
        Probe::UnknownVariant,
    ),
    channel_art_probe(
        "$.data.channel_slots[].backdrop.image_source",
        Probe::UnknownVariant,
    ),
    channel_art_probe(
        "$.data.channel_slots[].backdrop.image_source<catalog>.category",
        Probe::UnknownVariant,
    ),
    channel_art_probe(
        "$.data.channel_slots[].backdrop.crop",
        Probe::UnknownKey,
    ),
    Strict {
        root: "home_sources",
        path: "$.data.channels_config_v1",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "HomeChannelsConfigStateV1's own Deserialize reads an unknown state as Unsupported, as Android's does",
        ),
        fallback: CHANNELS_READ_ONLY,
    },
    Strict {
        root: "home_sources",
        path: "$.data.channels_config_v1<configured>",
        probe: Probe::UnknownKey,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "the configuration must have exactly the keys the server writes, as Android requires",
        ),
        fallback: CHANNELS_READ_ONLY,
    },
    Strict {
        root: "home_sources",
        path: "$.data.channels_config_v1<not_configured>",
        probe: Probe::UnknownKey,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "the configuration must have exactly the keys the server writes, as Android requires",
        ),
        fallback: CHANNELS_READ_ONLY,
    },
    Strict {
        root: "home_sources",
        path: "$.data.channels_config_v1<configured>.config",
        probe: Probe::UnknownKey,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "HomeChannelsConfigV1 is deny_unknown_fields (the server reads it back from its database too); the configuration reads as Unsupported",
        ),
        fallback: CHANNELS_READ_ONLY,
    },
    Strict {
        root: "home_sources",
        path: "$.data.row_sources.channels",
        probe: Probe::UnknownKey,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Android drops a channels descriptor with an unknown key (HomeRowSourcesSerializer), and a source-aware answer without one fails; the capabilities read applies the same rule, so this client asks such a server for the legacy read",
        ),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].items[].media_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeMediaType enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].items[].playback.hint",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomePlaybackHint enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].items[].playback.target_media_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeMediaType enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].items[].watch.state",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeWatchState enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].kind",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: KIND,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].source",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "the Channels row must carry its Channels source, as Android requires; on any other row an unknown kind reads as Unsupported (HomeRowSource's serde(other))",
        ),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.rows[].state",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeRowState enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_sources",
        path: "$.data.suggestions.enrollment",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: ENROLLMENT,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.catalog_status",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly(
            "Android's HomeCatalogStatus enum is strict",
        ),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.row_sources.channels",
        probe: Probe::UnknownKey,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "Android drops a channels descriptor with an unknown key (HomeRowSourcesSerializer)",
        ),
        fallback: "channels_supported reads false",
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].items[].media_id",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: MEDIA_ID,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].items[].media_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeMediaType enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].items[].playback.hint",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomePlaybackHint enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].items[].playback.target_media_type",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeMediaType enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].items[].watch.state",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeWatchState enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].kind",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: KIND,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].source",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "HomeRowSource's serde(other) reads an unknown kind as Unsupported, as Android's HomeSourceSerializer does",
        ),
        fallback: "the row's source reads as Unsupported",
    },
    Strict {
        root: "home_legacy",
        path: "$.data.rows[].state",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: Class::ResponseOnly("Android's HomeRowState enum is strict"),
        fallback: HOME_FAILS,
    },
    Strict {
        root: "home_legacy",
        path: "$.data.suggestions.enrollment",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Fails,
        class: ENROLLMENT,
        fallback: HOME_FAILS,
    },
    Strict {
        root: "series_watch",
        path: "$.data.seasons{}.episodes{}",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "an unknown episode state reads as unwatched, as Android maps any other state string (EpisodeStatusApi)",
        ),
        fallback: "the episode reads as unwatched",
    },
    Strict {
        root: "series_watch",
        path: "$.data.next_episode.reason",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "an unknown reason reads as Unknown, as Android keeps the string (NextEpisodeApi)",
        ),
        fallback: "the next episode's reason reads as Unknown",
    },
    Strict {
        root: "next_episode",
        path: "$.data.reason",
        probe: Probe::UnknownVariant,
        outcome: Outcome::Changes,
        class: Class::Tolerated(
            "an unknown reason reads as Unknown, as Android keeps the string (NextEpisodeApi)",
        ),
        fallback: "the next episode's reason reads as Unknown",
    },
];

/// The table's entries for `root`.
pub(crate) fn of(root: &str) -> BTreeSet<(&'static str, Probe, Outcome)> {
    TABLE
        .iter()
        .filter(|entry| entry.root == root)
        .map(|entry| (entry.path, entry.probe, entry.outcome))
        .collect()
}

/// The table's entries for `root`, one line each, for its shape snapshot.
pub(crate) fn render(root: &str) -> String {
    let mut out = String::new();
    for entry in TABLE.iter().filter(|entry| entry.root == root) {
        let (class, why) = match entry.class {
            Class::Shared(why) => ("shared", why),
            Class::ResponseOnly(why) => ("response-only, strict", why),
            Class::Tolerated(why) => ("response-only, tolerated", why),
        };
        out.push_str(&format!(
            "{}  {} {}  {class}: {why}  host: {}\n",
            entry.path,
            entry.probe.word(),
            entry.outcome.word(),
            entry.fallback
        ));
    }
    if out.is_empty() {
        out.push_str("(none)\n");
    }
    out
}

/// A tolerated path changes the projection, never fails it; a strict one
/// fails. No path is listed twice.
pub(crate) fn check_classes(table: &[Strict], failures: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for entry in table {
        if !seen.insert((entry.root, entry.path, entry.probe)) {
            failures.push(format!(
                "strict::TABLE lists {} {} twice",
                entry.root, entry.path
            ));
        }
        let tolerated = matches!(entry.class, Class::Tolerated(_));
        if tolerated != (entry.outcome == Outcome::Changes) {
            failures.push(format!(
                "strict::TABLE {} {}: a tolerated path changes the decode and a strict one fails it",
                entry.root, entry.path
            ));
        }
    }
}

mod tests {
    use super::*;

    fn entry(path: &'static str, outcome: Outcome, class: Class) -> Strict {
        Strict {
            root: "root",
            path,
            probe: Probe::UnknownVariant,
            outcome,
            class,
            fallback: "",
        }
    }

    #[test]
    fn only_a_tolerated_path_may_change_the_decode() {
        let mut failures = Vec::new();
        check_classes(
            &[
                entry("$.shared", Outcome::Fails, Class::Shared("a request")),
                entry(
                    "$.strict",
                    Outcome::Fails,
                    Class::ResponseOnly("Android"),
                ),
                entry(
                    "$.tolerated",
                    Outcome::Changes,
                    Class::Tolerated("other"),
                ),
            ],
            &mut failures,
        );
        assert!(failures.is_empty(), "{failures:?}");
        check_classes(
            &[
                entry("$.a", Outcome::Changes, Class::ResponseOnly("Android")),
                entry("$.b", Outcome::Fails, Class::Tolerated("other")),
                entry("$.c", Outcome::Changes, Class::Shared("a request")),
                entry("$.c", Outcome::Fails, Class::Shared("a request")),
            ],
            &mut failures,
        );
        assert_eq!(failures.len(), 4, "{failures:?}");
    }
}
