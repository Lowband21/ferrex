//! Convert host samples into validated edition coordinates. A stale bookmark
//! still has a compare-and-swap revision, but supplies no automatic resume.
use super::*;

/// Request one presentation with the host's tested output capabilities.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogOptions {
    /// Capabilities actually available on this device and output route.
    pub outputs: Outputs,
    /// Requested or selected presentation.
    pub presentation: Presentation,
    /// Edition UUID, when selected.
    pub edition: Option<String>,
    /// Rendition UUID, when selected.
    pub rendition: Option<String>,
}

/// A position relative to an edition part. The variants use different units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogLocation {
    /// Timed audio or video.
    Time {
        /// Logical part UUID.
        part: String,
        /// Time since the part started.
        offset_ms: u64,
    },
    /// Fixed-page resource.
    Page {
        /// Logical part UUID.
        part: String,
        /// Page index in the resource.
        page: u32,
        /// Fraction within the page, in millionths.
        within_page_ppm: u32,
    },
    /// Reflowable text.
    Text {
        /// Logical part UUID.
        part: String,
        /// Fragment identifier when available.
        fragment: Option<String>,
        /// Fallback fraction, in millionths.
        progression_ppm: u32,
    },
}

impl From<&Locator> for CatalogLocation {
    fn from(position: &Locator) -> Self {
        let part = position.part().0.to_string();
        match position {
            Locator::Time { offset_ms, .. } => Self::Time {
                part,
                offset_ms: *offset_ms,
            },
            Locator::Page {
                page,
                within_page_ppm,
                ..
            } => Self::Page {
                part,
                page: *page,
                within_page_ppm: *within_page_ppm,
            },
            Locator::Text {
                fragment,
                progression_ppm,
                ..
            } => Self::Text {
                part,
                fragment: fragment.clone(),
                progression_ppm: *progression_ppm,
            },
        }
    }
}
impl CatalogLocation {
    fn into_locator(self) -> Result<Locator, Refusal> {
        Ok(match self {
            Self::Time { part, offset_ms } => Locator::Time {
                part: PartId(id(&part)?),
                offset_ms,
            },
            Self::Page {
                part,
                page,
                within_page_ppm,
            } => Locator::Page {
                part: PartId(id(&part)?),
                page,
                within_page_ppm,
            },
            Self::Text {
                part,
                fragment,
                progression_ppm,
            } => Locator::Text {
                part: PartId(id(&part)?),
                fragment,
                progression_ppm,
            },
        })
    }
}

/// Presentation and saved position for a validated manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPlan {
    /// Library-qualified subject.
    pub target: CatalogTarget,
    /// Edition UUID, when selected.
    pub edition: String,
    /// Rendition UUID, when selected.
    pub rendition: String,
    /// Revision of the edition's coordinate space.
    pub manifest_revision: i64,
    /// Resource type code used to negotiate playback or reading.
    pub content: String,
    /// Requested or selected presentation.
    pub presentation: Presentation,
    /// Number of parts available through the windowed reader.
    pub part_count: u32,
    /// Resolve through the existing film or episode ticket service.
    pub film_ticket: bool,
    /// Use this in a subsequent position write, even when resume is absent.
    pub position_revision: i64,
    /// A position only when the current manifest can resolve it.
    pub resume: Option<CatalogLocation>,
}

/// An ordered segment or resource in one rendition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPart {
    /// Canonical ID within the owning library.
    pub id: String,
    /// Resource UUID. It alone grants no access.
    pub asset: String,
    /// Expected revision of the resource bytes.
    pub asset_revision: i64,
    /// Whole source duration, if known, in milliseconds.
    pub duration_ms: Option<u64>,
    /// First millisecond of a verified cue interval.
    pub start_ms: Option<u64>,
    /// Exclusive end of a verified cue interval in milliseconds.
    pub end_ms: Option<u64>,
    /// Index within a shared source whose cue points are unknown.
    pub shared_ordinal: Option<u32>,
}
impl From<&Part> for CatalogPart {
    fn from(p: &Part) -> Self {
        let (start_ms, end_ms, shared_ordinal) = match p.extent {
            Extent::Whole => (None, None, None),
            Extent::Shared { ordinal } => (None, None, Some(ordinal)),
            Extent::Segment { start_ms, end_ms } => {
                (Some(start_ms), Some(end_ms), None)
            }
        };
        Self {
            id: p.id.0.to_string(),
            asset: p.asset.0.to_string(),
            asset_revision: p.asset_revision,
            duration_ms: p.duration_ms,
            start_ms,
            end_ms,
            shared_ordinal,
        }
    }
}

/// Send the transient lease with the version header and authentication on
/// this resource only. Never add it to URLs, images, caches or logs.
#[derive(Clone)]
pub struct CatalogResource {
    /// Authenticated, origin-relative resource path.
    pub path: String,
    /// Header name for this resource's transient credential.
    pub lease_header: String,
    /// Sensitive value. Keep out of logs and persistent storage.
    pub lease_value: String,
    /// Unix milliseconds when the resource lease expires.
    pub expires_ms: i64,
}

/// A checked plan for a single catalog item. Resource access and position
/// commands stay bound to the grant that authorized this plan.
#[derive(Clone)]
pub struct OpenedCatalogItem {
    pub(super) playlist_group: bool,
    pub(super) profile_transfer: bool,
    pub(super) authority: Arc<Authority>,
    pub(super) plan: OpenPlan,
    pub(super) audio_kbps: Option<u16>,
}

impl OpenedCatalogItem {
    /// Pin a byte representation for the whole plan. Checks on the
    /// original account, lease and source still apply to every range.
    pub fn listening_at(
        &self,
        current: &FeatureGrant,
        kbps: u16,
    ) -> Result<Self, Refusal> {
        self.authority.check(current)?;
        if !matches!(kbps, 128 | 256)
            || self.plan.manifest.kind != ItemKind::Recording
            || self.playback(current)?.video
        {
            return Err(Refusal::Unsupported);
        }
        Ok(Self {
            audio_kbps: Some(kbps),
            ..self.clone()
        })
    }

    /// Build a non-authorizing watch party identifier from the guest's own
    /// open plan. Compare again after every round trip and before playback.
    pub fn video_selection(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogVideoSelection, Refusal> {
        self.authority.check(current)?;
        if self.profile_transfer
            || self.plan.delivery != Delivery::CatalogResource
            || self.plan.presentation != Presentation::Video
        {
            return Err(Refusal::Unsupported);
        }
        let selection = VideoSelection::from_manifest(&self.plan.manifest)
            .ok_or(Refusal::Unsupported)?;
        Ok(CatalogVideoSelection {
            item: selection.item.to_string(),
            file: selection.file.to_string(),
            episode: selection.episode,
        })
    }

    /// Resolve a saved position only if it matches this edition and revision.
    pub fn summary(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogPlan, Refusal> {
        self.authority.check(current)?;
        let m = &self.plan.manifest;
        let saved = self.plan.position.as_ref();
        let resume = saved
            .filter(|s| m.resolve(&s.bookmark).is_some())
            .map(|s| CatalogLocation::from(&s.bookmark.location));
        Ok(CatalogPlan {
            target: m.target.into(),
            edition: m.edition.0.to_string(),
            rendition: m.rendition.0.to_string(),
            manifest_revision: m.revision,
            content: m.content.code().into(),
            presentation: self.plan.presentation,
            part_count: m.parts.len() as u32,
            film_ticket: self.plan.delivery == Delivery::FilmTicket,
            position_revision: saved.map_or(0, |s| s.revision),
            resume,
        })
    }

    /// Read at most WINDOW_MAX ordered parts from the requested index.
    pub fn parts(
        &self,
        current: &FeatureGrant,
        start: u32,
        count: u32,
    ) -> Result<Vec<CatalogPart>, Refusal> {
        self.authority.check(current)?;
        if count == 0 || count as usize > crate::WINDOW_MAX {
            return Err(Refusal::Invalid);
        }
        let parts = self
            .plan
            .manifest
            .parts
            .get(start as usize..)
            .ok_or(Refusal::Invalid)?;
        Ok(parts.iter().take(count as usize).map(Into::into).collect())
    }

    /// Authorize the exact part against this plan and the host time in Unix milliseconds.
    pub fn resource(
        &self,
        current: &FeatureGrant,
        part: &str,
        now_ms: i64,
    ) -> Result<CatalogResource, Refusal> {
        self.authority.check(current)?;
        let lease = self.plan.lease.as_ref().ok_or(Refusal::Unsupported)?;
        let expires_ms = lease.expires_at.timestamp_millis();
        if expires_ms <= now_ms {
            return Err(Refusal::Stale);
        }
        let m = &self.plan.manifest;
        let id = PartId(id(part)?);
        let p = m
            .parts
            .iter()
            .find(|p| p.id == id)
            .ok_or(Refusal::Invalid)?;
        let request = ResourceRequest {
            lease_id: lease.id,
            target: m.target,
            edition: m.edition,
            rendition: m.rendition,
            part: id,
            manifest_revision: m.revision,
            asset_revision: p.asset_revision,
        };
        Ok(CatalogResource {
            path: match self.audio_kbps {
                None if self.profile_transfer => {
                    format!("{}/offline", request.path())
                }
                None => request.path(),
                Some(kbps) => format!("{}/audio/{kbps}", request.path()),
            },
            lease_header: LEASE_HEADER.into(),
            lease_value: lease.id.to_string(),
            expires_ms,
        })
    }

    /// Prepare a revision-checked write that can be retried with the same operation ID.
    pub fn position(
        &self,
        operation_id: &str,
        expected_revision: i64,
        location: CatalogLocation,
    ) -> Result<CatalogCall, Refusal> {
        if self.profile_transfer
            || self.plan.delivery != Delivery::CatalogResource
        {
            return Err(Refusal::Unsupported);
        }
        let m = &self.plan.manifest;
        let bookmark = Bookmark {
            target: m.target,
            edition: m.edition,
            manifest_revision: m.revision,
            location: location.into_locator()?,
        };
        if expected_revision < 0
            || expected_revision == i64::MAX
            || m.resolve(&bookmark).is_none()
        {
            return Err(Refusal::Invalid);
        }
        let command = SavePosition {
            operation_id: id(operation_id)?,
            expected_revision,
            rendition: m.rendition,
            bookmark,
        };
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(m.kind.family()),
            subject: Subject::Position(command, None),
        })
    }
}

/// One clock serves sound, video and local visualization. A shared source
/// without cue points is playable as a whole, with no episode-relative seek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTimeline {
    /// First source millisecond of this part.
    pub source_start_ms: u64,
    /// Exclusive source end, if known.
    pub source_end_ms: Option<u64>,
    /// Validated source seek target for this part, if any.
    pub resume_source_ms: Option<u64>,
    /// Several items share this file without known cue boundaries.
    pub shared_file: bool,
    /// The chosen source contains sound.
    pub audio: bool,
    /// The presentation requires a video surface.
    pub video_surface: bool,
    /// The host should attach its own local audio analysis.
    pub visualize: bool,
}

impl OpenedCatalogItem {
    /// Map a timed presentation to source coordinates for this part.
    pub fn timeline(
        &self,
        current: &FeatureGrant,
        part: &str,
    ) -> Result<CatalogTimeline, Refusal> {
        self.authority.check(current)?;
        let manifest = &self.plan.manifest;
        if !manifest.content.timed() {
            return Err(Refusal::Unsupported);
        }
        let key = PartId(id(part)?);
        let selected = manifest
            .parts
            .iter()
            .find(|p| p.id == key)
            .ok_or(Refusal::Invalid)?;
        let (source_start_ms, source_end_ms, shared_file) =
            match selected.extent {
                Extent::Segment { start_ms, end_ms } => {
                    (start_ms, Some(end_ms), false)
                }
                Extent::Shared { .. } => (0, selected.duration_ms, true),
                Extent::Whole => (0, selected.duration_ms, false),
            };
        let resume_source_ms = self
            .plan
            .position
            .as_ref()
            .and_then(|saved| manifest.resolve(&saved.bookmark))
            .and_then(|pos| match pos {
                ResolvedPosition::Time { part, source_ms }
                    if part.id == key =>
                {
                    Some(source_ms)
                }
                _ => None,
            });
        Ok(CatalogTimeline {
            source_start_ms,
            source_end_ms,
            resume_source_ms,
            shared_file,
            audio: manifest.content.audio(),
            video_surface: self.plan.presentation == Presentation::Video,
            visualize: self.plan.presentation == Presentation::Visualize,
        })
    }

    /// Guard both ends of a segment before reporting a sample. End is
    /// exclusive. Samples before the cue or at EOF cannot become a resume.
    pub fn time_location(
        &self,
        current: &FeatureGrant,
        part: &str,
        source_ms: u64,
    ) -> Result<CatalogLocation, Refusal> {
        let range = self.timeline(current, part)?;
        if range.shared_file {
            return Err(Refusal::Unsupported);
        }
        let offset_ms = source_ms
            .checked_sub(range.source_start_ms)
            .filter(|_| {
                source_ms < range.source_end_ms.unwrap_or(i64::MAX as u64)
            })
            .ok_or(Refusal::Invalid)?;
        Ok(CatalogLocation::Time {
            part: part.to_owned(),
            offset_ms,
        })
    }
}

/// A single playable resource or a verified video interval. Local transport,
/// progress, marks and offline activity always use the episode clock.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogPlayback {
    /// The selected part, required for both lease and progress.
    pub part: String,
    /// True for a video presentation, independent of any cover attachment.
    pub video: bool,
    /// The absolute media time of episode zero, including zero for a
    /// bounded first episode. None means play the entire file.
    #[serde(default)]
    pub clip_start_ms: Option<u64>,
    /// Duration from inventory when known, never inferred from file size.
    pub duration_ms: Option<u64>,
    /// Episode-relative seek point resolved by the manifest.
    pub resume_ms: Option<u64>,
    /// Even a stale, unresolvable bookmark participates in write ordering.
    pub revision: i64,
    /// Absent for original quality.
    pub audio_kbps: Option<u16>,
}

impl CatalogSession {
    /// Bridge the four existing library kinds into the normal typed resolver.
    /// A personal clip can never become a movie by reusing its UUID.
    pub fn reference(
        &self,
        current: &FeatureGrant,
        title: &CatalogTitle,
    ) -> Result<crate::references::ContentId, Refusal> {
        use crate::references::{ContentId, ContentKind};
        self.authority.check(current)?;
        let target = title.target.reference()?;
        let kind =
            ItemKind::from_code(&title.kind).ok_or(Refusal::Unsupported)?;
        // Only the movie and TV projections own specialist media IDs.
        // Local anime uses the same kinds but always requires a scoped plan.
        if self.call(target.library, Subject::Detail(target))?.family
            != Some(kind.family())
        {
            return Err(Refusal::Invalid);
        }
        let kind = match kind {
            ItemKind::Movie => ContentKind::Movie,
            ItemKind::Series => ContentKind::Series,
            ItemKind::Season => ContentKind::Season,
            ItemKind::Episode => ContentKind::Episode,
            _ => return Err(Refusal::Unsupported),
        };
        Ok(ContentId {
            kind,
            media_id: title.target.item.clone(),
        })
    }

    /// Open from a checked detail. Audio requests explicitly suppress video.
    /// An explicit rendition must belong to this detail and be available.
    pub fn play(
        &self,
        detail: &CatalogDetail,
        rendition: Option<&str>,
    ) -> Result<CatalogCall, Refusal> {
        let (selected, presentation, outputs) =
            detail.playback_choice(rendition)?;
        self.open(
            &detail.summary,
            CatalogOptions {
                presentation,
                outputs,
                edition: Some(selected.edition.clone()),
                rendition: Some(selected.rendition.clone()),
            },
        )
    }
}

impl CatalogDetail {
    /// The same default file used by Play. Queues must never promote a
    /// video ahead of audio just because the video is also playable.
    pub fn preferred_playback(&self) -> Option<&CatalogChoice> {
        self.playback_choice(None).ok().map(|(file, _, _)| file)
    }

    fn playback_choice(
        &self,
        rendition: Option<&str>,
    ) -> Result<(&CatalogChoice, Presentation, Outputs), Refusal> {
        let kind = ItemKind::from_code(&self.summary.kind)
            .ok_or(Refusal::Unsupported)?;
        let presentation = match kind {
            ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::PersonalVideo
            | ItemKind::Upload => Presentation::Video,
            ItemKind::Recording
                if self.media.as_ref().is_some_and(|m| m.video)
                    || rendition.is_some_and(|id| {
                        self.choices.iter().any(|r| {
                            r.rendition == id
                                && r.content == Content::AudioVideo.code()
                        })
                    }) =>
            {
                Presentation::Video
            }
            ItemKind::Recording
            | ItemKind::PodcastEpisode
            | ItemKind::Audiobook => Presentation::Audio,
            _ => return Err(Refusal::Unsupported),
        };
        let outputs = Outputs {
            audio: true,
            video: presentation == Presentation::Video,
            ..Default::default()
        };
        // Detail returns server preference order. Pin even the default choice
        // so a stale Play cannot silently select a different edition or file.
        let selected = self
            .choices
            .iter()
            .find(|candidate| {
                rendition.is_none_or(|id| candidate.rendition == id)
                    && candidate.available
                    && candidate.playable
                    // An album's default Listen action must never select a
                    // video in place of a missing audio representation.
                    && (kind!=ItemKind::Recording || presentation!=Presentation::Audio
                        || candidate.content==Content::Audio.code())
                    && Content::from_code(&candidate.content).is_some_and(|c| {
                        outputs.select(kind, c, presentation).is_some()
                    })
            })
            .ok_or(Refusal::Unsupported)?;
        Ok((selected, presentation, outputs))
    }
}

impl OpenedCatalogItem {
    /// Reject a reader, a film ticket, a shared file without cues or a
    /// multipart plan instead of silently playing the wrong part.
    pub fn playback(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogPlayback, Refusal> {
        self.authority.check(current)?;
        let m = &self.plan.manifest;
        let [part] = m.parts.as_slice() else {
            return Err(Refusal::Unsupported);
        };
        if self.plan.delivery != Delivery::CatalogResource
            || !(part.extent == Extent::Whole
                || (matches!(part.extent, Extent::Segment { .. })
                    && self.plan.presentation == Presentation::Video))
            || !matches!(
                self.plan.presentation,
                Presentation::Video
                    | Presentation::Audio
                    | Presentation::Visualize
            )
            || (self.plan.presentation != Presentation::Video
                && m.content.video())
        {
            return Err(Refusal::Unsupported);
        }
        let id = part.id.0.to_string();
        let timeline = self.timeline(current, &id)?;
        Ok(CatalogPlayback {
            part: id,
            video: timeline.video_surface,
            clip_start_ms: matches!(part.extent, Extent::Segment { .. })
                .then_some(timeline.source_start_ms),
            duration_ms: timeline
                .source_end_ms
                .and_then(|end| end.checked_sub(timeline.source_start_ms)),
            resume_ms: timeline
                .resume_source_ms
                .and_then(|time| time.checked_sub(timeline.source_start_ms)),
            revision: self.plan.position.as_ref().map_or(0, |p| p.revision),
            audio_kbps: self.audio_kbps,
        })
    }

    /// Associate a confirmed decoder checkpoint with a single playback.
    pub fn checkpoint(
        &self,
        current: &FeatureGrant,
        operation_id: &str,
        expected_revision: i64,
        source_ms: u64,
        finished: bool,
        played_ms: u64,
    ) -> Result<CatalogCall, Refusal> {
        let mut call = self.save_time(
            current,
            operation_id,
            expected_revision,
            source_ms,
        )?;
        if matches!(
            self.plan.manifest.kind,
            ItemKind::Recording | ItemKind::Movie | ItemKind::Episode
        ) {
            if finished && source_ms != 0 {
                return Err(Refusal::Invalid);
            }
            let lease = self.plan.lease.as_ref().ok_or(Refusal::Invalid)?.id;
            if let Subject::Position(_, event) = &mut call.subject {
                *event = Some(PlaybackEvidence {
                    lease,
                    finished,
                    played_ms: Some(played_ms),
                });
            }
        }
        Ok(call)
    }

    /// Bind a sample to the very same resource used to load the decoder.
    pub fn save_time(
        &self,
        current: &FeatureGrant,
        operation_id: &str,
        expected_revision: i64,
        source_ms: u64,
    ) -> Result<CatalogCall, Refusal> {
        let playback = self.playback(current)?;
        let absolute = source_ms
            .checked_add(playback.clip_start_ms.unwrap_or_default())
            .ok_or(Refusal::Invalid)?;
        let location = self.time_location(current, &playback.part, absolute)?;
        self.position(operation_id, expected_revision, location)
    }
}

/// Validate an inclusive bounded range and return the complete size.
/// A redirect, truncated response, or full body is never a partial read.
pub fn catalog_range(
    first: u64,
    last: u64,
    status: u16,
    version: &str,
    content_range: &str,
    media_type: &str,
    count: u64,
) -> Result<u64, Refusal> {
    let total = content_range
        .strip_prefix(&format!("bytes {first}-{last}/"))
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n > last && *n <= i64::MAX as u64)
        .ok_or(Refusal::Invalid)?;
    if status != 206
        || version != VERSION
        || first > last
        || last - first >= 1024 * 1024
        || count != last - first + 1
        || !(media_type.starts_with("video/")
            || media_type.starts_with("audio/"))
        || media_type.chars().any(char::is_control)
    {
        return Err(Refusal::Invalid);
    }
    Ok(total)
}

/// Public programme identity. A resource request always uses a separate lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogVideoSelection {
    /// The logical film or episode.
    pub item: String,
    /// The precise revision of the rendered cut.
    pub file: String,
    /// Distinguish episodes from films.
    pub episode: bool,
}

impl CatalogSession {
    /// A playlist renderer can use its own delivery settings, but must open
    /// the exact recording and cut that were admitted into this live room.
    pub fn play_in_group(
        &self,
        detail: &CatalogDetail,
        station: &str,
        occurrence: &str,
        rendition: &str,
        file: &str,
    ) -> Result<CatalogCall, Refusal> {
        let mut call = self.play(detail, Some(rendition))?;
        let Subject::Open(request, kind) = call.subject else {
            return Err(Refusal::Invalid);
        };
        if !matches!(
            (call.family, kind),
            (Some(LibraryFamily::Music), ItemKind::Recording)
                | (
                    Some(LibraryFamily::MixedVideo),
                    ItemKind::Movie | ItemKind::Episode
                )
        ) {
            return Err(Refusal::Unsupported);
        }
        call.subject = Subject::Group(
            PlaylistOpen {
                station: id(station)?,
                occurrence: id(occurrence)?,
                file: id(file)?,
                request,
            },
            kind,
        );
        Ok(call)
    }
}

impl OpenedCatalogItem {
    /// True for a synchronized session with its own bookmark.
    pub fn playlist_group(&self) -> bool {
        self.playlist_group
    }

    /// A solo audio open cannot be turned into a group output by a stale
    /// party event. The group open has already verified this exact cut.
    pub fn party_selection(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogVideoSelection, Refusal> {
        if !self.playlist_group
            || self.plan.manifest.kind != ItemKind::Recording
        {
            return self.video_selection(current);
        }
        self.authority.check(current)?;
        let manifest = &self.plan.manifest;
        Ok(CatalogVideoSelection {
            item: manifest.target.item.0.to_string(),
            file: playlist_file(manifest).ok_or(Refusal::Invalid)?.to_string(),
            episode: false,
        })
    }
}
