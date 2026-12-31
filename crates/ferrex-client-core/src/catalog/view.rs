//! Small host-facing windows and relative resource paths.
use super::*;

/// A library visible to this account. No owner or filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogFolder {
    /// Canonical ID within the owning library.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Stable family code.
    pub family: String,
    /// Reading also requires ownership or explicit membership.
    pub is_private: bool,
    /// Disabled libraries have no browse or open calls.
    pub enabled: bool,
}
impl CatalogFolder {
    /// These libraries have their own catalog pages in the ordinary picker.
    pub fn browsable(&self) -> bool {
        self.enabled
            && match self.family.as_str() {
                "personal_videos" => self.is_private,
                "music" | "mixed_video" => !self.is_private,
                _ => false,
            }
    }
}

impl From<&CatalogLibrary> for CatalogFolder {
    fn from(l: &CatalogLibrary) -> Self {
        Self {
            id: l.id.0.to_string(),
            name: l.name.clone(),
            family: l.family.code().into(),
            is_private: l.private,
            enabled: l.enabled,
        }
    }
}

/// Both UUIDs are required, including when two libraries contain the same file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogTarget {
    /// Library UUID.
    pub library: String,
    /// Item UUID within the library.
    pub item: String,
}
impl From<ItemRef> for CatalogTarget {
    fn from(target: ItemRef) -> Self {
        Self {
            library: target.library.0.to_string(),
            item: target.item.0.to_string(),
        }
    }
}
impl CatalogTarget {
    pub(super) fn reference(&self) -> Result<ItemRef, Refusal> {
        Ok(ItemRef {
            library: LibraryId(id(&self.library)?),
            item: ItemId(id(&self.item)?),
        })
    }
}

/// Display and opening hints for one library-qualified result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogTitle {
    /// Library-qualified subject.
    pub target: CatalogTarget,
    /// Namespaced kind. A future kind remains displayable.
    pub kind: String,
    /// Display title.
    pub title: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// The subject is available and its kind is understood by this client.
    pub available: bool,
    /// Versioned relative path, when a cover exists.
    pub cover_path: Option<String>,
    /// Compact release or track context for lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byline: Option<String>,
    /// Predecessor across a numbering gap. Stop before automatically jumping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_from: Option<String>,
}

impl From<Summary> for CatalogTitle {
    fn from(s: Summary) -> Self {
        let cover_path = s.cover_revision.map(|revision| {
            ArtworkRequest {
                target: s.target,
                slot: ArtSlot::Cover,
                revision,
            }
            .path()
        });
        Self {
            target: s.target.into(),
            available: s.available && s.known_kind().is_some(),
            kind: s.kind,
            byline: s.byline,
            gap_from: s.gap_from.map(|id| id.0.to_string()),
            title: s.title,
            revision: s.revision,
            cover_path,
        }
    }
}

/// One additional Home or Search row. The qualified target on each card
/// identifies the library and the authoritative detail to open on selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogShelf {
    /// Stable within a Home or Search presentation.
    pub key: String,
    /// Short heading for the row.
    pub label: String,
    /// Individually qualified entries.
    pub titles: Vec<CatalogTitle>,
    /// Parallel presentation metadata, empty on an earlier host.
    pub cards: Vec<CatalogCard>,
}

/// A single title window from a stable snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPage {
    /// Library UUID.
    pub library: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Titles in server order.
    pub titles: Vec<CatalogTitle>,
    /// Search refinements for the selected metadata field.
    pub terms: Vec<String>,
    /// Only grid reads return indexed cards and a filtered count.
    pub grid: Option<CatalogGrid>,
}

/// One changed subject. Several edits can coalesce into a single entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogInvalidation {
    /// Library-qualified subject.
    pub target: CatalogTarget,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Drop the subject from local results.
    pub removed: bool,
}

/// Invalidate this window before committing its watermark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChanges {
    /// Library UUID.
    pub library: String,
    /// Latest publication at the time of the read.
    pub head: i64,
    /// Advance to this revision only after applying every entry.
    pub through: i64,
    /// Discard the previous snapshot and start a new one.
    pub reset: bool,
    /// Ordered entries in this window.
    pub entries: Vec<CatalogInvalidation>,
}

/// One occurrence of a child in an ordering, including repetitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPlacement {
    /// Canonical ID within the owning library.
    pub id: String,
    /// Subject to resolve when this occurrence is selected.
    pub child: CatalogTarget,
    /// Edition UUID, when selected.
    pub edition: Option<String>,
    /// Sort position within this scheme.
    pub position: u32,
}

/// An ordered window of placements under a parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChildren {
    /// Container whose ordering was requested.
    pub parent: CatalogTarget,
    /// Order identifier supplied by the family.
    pub scheme: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Ordered entries in this window.
    pub entries: Vec<CatalogPlacement>,
    /// Titles for the same occurrences, if the server included them.
    pub page: Option<CatalogPage>,
    /// One card per placement including repeated titles, or none on an earlier host.
    pub cards: Vec<CatalogCard>,
}

/// An edition and one of its representations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChoice {
    /// Edition UUID, when selected.
    pub edition: String,
    /// Rendition UUID, when selected.
    pub rendition: String,
    /// Edition label, if known.
    pub label: Option<String>,
    /// Resource type code used to negotiate playback or reading.
    pub content: String,
    /// The subject is available and its kind is understood by this client.
    pub available: bool,
    /// A supported choice for the built-in player or the film and TV planner.
    pub playable: bool,
    /// The item occupies this entire file. A shared video can still play online.
    pub whole_file: bool,
}

/// An authorized artwork slot with its normalized dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogImage {
    /// Artwork role.
    pub slot: String,
    /// Authenticated, origin-relative resource path.
    pub path: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl CatalogImage {
    /// Resolve a landscape still from this occurrence. Never accept a URL
    /// or an owner from the compact card itself.
    pub fn episode_still(
        title: &CatalogTitle,
        card: &CatalogCard,
    ) -> Option<Self> {
        if title.kind != "tv.episode" {
            return None;
        }
        Self::video_still(title, card)
    }

    /// A music recording may use the same signed thumbnail slot as an
    /// episode only when its recording card identifies a video.
    pub fn video_still(
        title: &CatalogTitle,
        card: &CatalogCard,
    ) -> Option<Self> {
        let info = card.still.as_ref()?;
        if !title.available
            || !(title.kind == "tv.episode"
                || title.kind == "music.recording" && card.video)
            || info.slot != ArtSlot::Thumbnail
            || info.width == 0
            || info.height == 0
            || info.revision <= 0
        {
            return None;
        }
        let target = title.target.reference().ok()?;
        Some(Self {
            slot: info.slot.code().into(),
            path: ArtworkRequest {
                target,
                slot: info.slot,
                revision: info.revision,
            }
            .path(),
            width: info.width,
            height: info.height,
        })
    }
}

/// One playable credit in another library on the same server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTheme {
    /// Opening, ending, insert or theme.
    pub role: String,
    /// A library-qualified audio recording.
    pub song: CatalogTitle,
}

/// Additional fields for the selected title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDetail {
    /// Presentation totals and an optional next episode in the preferred order.
    pub overview: Option<CatalogOverview>,
    /// Local tags, lyrics and markers for this title.
    pub media: Option<CatalogNotes>,
    /// Title from the same read.
    pub summary: CatalogTitle,
    /// Explicit soundtrack links available to this account.
    pub themes: Vec<CatalogTheme>,
    /// Resolves through the normal collection and its current access policy.
    pub collection_video: Option<String>,
    /// Schemes available for child windows.
    pub orderings: Vec<String>,
    /// Renditions in preference order.
    pub choices: Vec<CatalogChoice>,
    /// Ordered contributors and roles.
    pub credits: Vec<Credit>,
    /// Additional credits exist beyond the detail limit.
    pub more_credits: bool,
    /// One normalized image per available role.
    pub artwork: Vec<CatalogImage>,
    /// Recognized local source information for an imported upload.
    pub uploaded: Option<UploadInfo>,
    /// Publication date in ISO calendar format, if known.
    pub published_on: Option<String>,
    /// Album name supplied by local metadata.
    pub album: Option<String>,
}

impl From<Detail> for CatalogDetail {
    fn from(d: Detail) -> Self {
        let target = d.summary.target;
        let kind = d.summary.known_kind();
        let choices = d
            .renditions
            .into_iter()
            .map(|r| CatalogChoice {
                edition: r.edition.0.to_string(),
                rendition: r.rendition.0.to_string(),
                label: r.label,
                content: r.content.code().into(),
                available: r.available && kind.is_some(),
                whole_file: r.whole_file,
                playable: r.available
                    && match kind {
                        // The existing movie and TV planner owns shared episodes.
                        Some(ItemKind::Movie | ItemKind::Episode) => true,
                        Some(ItemKind::PersonalVideo | ItemKind::Upload) => {
                            r.whole_file && r.content.video()
                        }
                        Some(
                            ItemKind::PodcastEpisode | ItemKind::Audiobook,
                        ) => r.whole_file && r.content == Content::Audio,
                        Some(ItemKind::Recording) => {
                            r.whole_file && r.content.audio()
                        }
                        _ => false,
                    },
            })
            .collect();
        let artwork = d
            .artwork
            .into_iter()
            .map(|a| CatalogImage {
                slot: a.slot.code().into(),
                width: a.width,
                height: a.height,
                path: ArtworkRequest {
                    target,
                    slot: a.slot,
                    revision: a.revision,
                }
                .path(),
            })
            .collect();
        Self {
            overview: d.overview,
            summary: d.summary.into(),
            collection_video: d.collection_video.map(|id| id.to_string()),
            themes: d
                .themes
                .into_iter()
                .map(|link| CatalogTheme {
                    role: link.role,
                    song: link.song.into(),
                })
                .collect(),
            media: d.media.map(Into::into),
            choices,
            artwork,
            credits: d.credits,
            more_credits: d.more_credits,
            orderings: d.orderings,
            uploaded: d.uploaded,
            published_on: d.published_on.map(|d| d.to_string()),
            album: d.album,
        }
    }
}

/// The server's acknowledgement of the exact position command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogReceipt {
    /// Caller-supplied command UUID.
    pub operation_id: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
}

impl CatalogSession {
    /// Reconstruct the exact authorized cover path, including its revision,
    /// before any host attaches an account credential.
    pub fn cover(
        &self,
        title: &CatalogTitle,
        current: &FeatureGrant,
    ) -> Result<String, Refusal> {
        let path = title.cover_path.as_deref().ok_or(Refusal::Invalid)?;
        self.artwork_path(title, ArtSlot::Cover, path, current)
    }

    /// Authenticate a detail image using the same library, item and slot as
    /// its descriptor. Never pass a server-supplied URL on to the HTTP client.
    pub fn artwork(
        &self,
        title: &CatalogTitle,
        image: &CatalogImage,
        current: &FeatureGrant,
    ) -> Result<String, Refusal> {
        let slot = match image.slot.as_str() {
            "thumbnail" => ArtSlot::Thumbnail,
            "backdrop" => ArtSlot::Backdrop,
            "cover" if title.cover_path.as_deref() == Some(&image.path) => {
                ArtSlot::Cover
            }
            _ => return Err(Refusal::Invalid),
        };
        self.artwork_path(title, slot, &image.path, current)
    }

    fn artwork_path(
        &self,
        title: &CatalogTitle,
        slot: ArtSlot,
        path: &str,
        current: &FeatureGrant,
    ) -> Result<String, Refusal> {
        self.authority.check(current)?;
        let target = title.target.reference()?;
        self.call(target.library, Subject::Detail(target))?;
        let revision = path
            .rsplit('/')
            .next()
            .and_then(|part| part.parse::<i64>().ok())
            .filter(|r| *r > 0)
            .ok_or(Refusal::Invalid)?;
        let expected = ArtworkRequest {
            target,
            slot,
            revision,
        }
        .path();
        if expected != path {
            return Err(Refusal::Invalid);
        }
        Ok(expected)
    }
}

/// Associated audio, music video or alternate cut.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogRelated {
    /// Item in this same library.
    pub item: String,
    /// Display name.
    pub title: String,
    /// Whether this cut has picture.
    pub video: bool,
    /// Only true for an explicit link with a verified matching duration.
    pub same_timeline: bool,
}

/// Bounded annotations for a native title page and its playback session.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub struct CatalogNotes {
    /// Current viewer only.
    pub viewer: Option<ViewerFacts>,
    /// Account-scoped speakers. The room queue belongs to Music Assistant.
    pub rooms: Vec<MusicRoom>,
    /// A music video is an intentional video choice, never a second audio track.
    pub video: bool,
    /// Artist names in credited order.
    pub artists: Vec<String>,
    /// Album-level credits.
    pub album_artists: Vec<String>,
    /// Source genres.
    pub genres: Vec<String>,
    /// One-based disc if known.
    pub disc: Option<u16>,
    /// Track label within the disc.
    pub track: Option<u16>,
    /// Original audio codec and format.
    pub quality: String,
    /// Original audio sampling frequency in Hz, when detected.
    pub sample_rate: Option<u32>,
    /// Sample-accurate AAC presentation length for the original file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aac_frames: Option<u64>,
    /// Original channel count, when detected.
    pub channels: Option<u16>,
    /// Peak-limited linear trim for players whose per-item volume is 0–1.
    /// 65535 means unity. Neither value changes device volume.
    pub track_level: u16,
    /// Album trim falls back to the track when no album gain was supplied.
    pub album_level: u16,
    /// Track gain in millidecibels.
    pub track_gain_mdb: Option<i32>,
    /// Album gain in millidecibels.
    pub album_gain_mdb: Option<i32>,
    /// Track peak in millionths of full scale.
    pub track_peak: Option<u32>,
    /// Album peak in millionths of full scale.
    pub album_peak: Option<u32>,
    /// Compact release and edition labels, in presentation order.
    pub descriptors: Vec<String>,
    /// Original, translated or alternate titles.
    pub aliases: Vec<String>,
    /// Description of the selected film or episode, when visible to this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    /// Series display name.
    pub series: Option<String>,
    /// Display label independent of watch identity.
    pub episode: Option<String>,
    /// Release numbering.
    pub absolute: Option<String>,
    /// Season number including season zero.
    pub season: Option<u16>,
    /// Audio languages from the selected file.
    pub languages: Vec<String>,
    /// Available embedded subtitle languages.
    pub subtitles: Vec<String>,
    /// Disc indexes on the source clock.
    pub cue_tracks: Vec<CueTrack>,
    /// Supplied lyric text with optional timing.
    pub lyrics: Option<Lyrics>,
    /// Explicit label for the default sheet.
    #[serde(default)]
    pub lyric_language: Option<String>,
    /// Additional local languages. Each sheet has its own source clock.
    #[serde(default)]
    pub lyric_tracks: Vec<LyricTrack>,
    /// Confirmed intervals for the local edition.
    pub markers: Vec<Marker>,
    /// Authorized presentations of the same work.
    pub related: Vec<CatalogRelated>,
}

fn listening_trim(gain: Option<i32>, peak: Option<u32>) -> u16 {
    let Some(gain) = gain else { return u16::MAX };
    let requested = 10_f64.powf(f64::from(gain.clamp(-60_000, 0)) / 20_000.);
    let ceiling =
        1_000_000. / f64::from(peak.unwrap_or_default().max(1_000_000));
    (requested.min(ceiling) * f64::from(u16::MAX)).floor() as u16
}

#[cfg(test)]
#[test]
fn catalog_mobile_leveling_keeps_untagged_audio_at_unity_and_limits_peaks() {
    assert_eq!(listening_trim(None, Some(2_000_000)), u16::MAX);
    assert_eq!(listening_trim(Some(4_000), None), u16::MAX);
    assert_eq!(listening_trim(Some(-100), Some(2_000_000)), 32767);
    assert!((32760..=32780).contains(&listening_trim(Some(-6020), None)));
    assert_eq!(listening_trim(Some(i32::MAX), Some(0)), u16::MAX);
}

impl From<MediaNotes> for CatalogNotes {
    fn from(value: MediaNotes) -> Self {
        let music = value.music.unwrap_or_default();
        let anime = value.anime.unwrap_or_default();
        let mut descriptors = Vec::new();
        let season = anime.release_season();
        if let Some(name) = &anime.franchise
            && Some(name) != anime.series.as_ref()
        {
            descriptors.push(format!("Franchise · {name}"));
        }
        if let Some(format) = anime.format {
            descriptors.push(format);
        }
        if let (Some(date), Some(season)) = (anime.released, season) {
            descriptors.push(format!("{season} · {date}"));
        } else if let Some(year) = anime.year.or(music.year) {
            descriptors.push(year.to_string());
        }
        if anime.optional {
            descriptors.push("Optional".into());
        }
        if let Some(group) = anime.group {
            descriptors.push(group);
        }
        if let Some(cut) = anime.cut {
            descriptors.push(cut);
        }
        if anime.preferred_cut {
            descriptors.push("Preferred version".into());
        }
        if let Some(version) = anime.version {
            descriptors.push(format!("Version {version}"));
        }
        if !anime.studios.is_empty() {
            descriptors.push(anime.studios.join(", "));
        }
        descriptors.extend(
            [
                music.edition,
                music.work,
                music.movement,
                music.label,
                music.catalog_number,
                music.country,
            ]
            .into_iter()
            .flatten(),
        );
        if let Some(original) =
            music.original_year.filter(|y| Some(*y) != music.year)
        {
            descriptors.push(format!("First released {original}"));
        }
        let mut genres = music.genres;
        genres.extend(anime.genres);
        let quality = [
            music.codec.map(|s| s.to_uppercase()),
            music.bits_per_sample.map(|v| format!("{v}-bit")),
            music
                .sample_rate
                .map(|v| format!("{} kHz", v as f32 / 1000.)),
            music.bitrate.map(|v| format!("{} kbps", v / 1000)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        Self {
            viewer: value.viewer,
            rooms: value.rooms,
            sample_rate: music.sample_rate,
            aac_frames: music.aac_frames,
            channels: music.channels,
            cue_tracks: music.cue_tracks,
            video: music.video,
            artists: music.artists,
            album_artists: music.album_artists,
            genres,
            descriptors,
            disc: music.disc,
            track: music.track,
            quality,
            track_level: listening_trim(music.track_gain_mdb, music.track_peak),
            album_level: if music.album_gain_mdb.is_some() {
                listening_trim(
                    music.album_gain_mdb,
                    music.album_peak.or(music.track_peak),
                )
            } else {
                listening_trim(music.track_gain_mdb, music.track_peak)
            },
            track_gain_mdb: music.track_gain_mdb,
            album_gain_mdb: music.album_gain_mdb,
            track_peak: music.track_peak,
            album_peak: music.album_peak,
            aliases: anime.aliases,
            synopsis: anime.synopsis,
            episode: anime.episode,
            absolute: anime.absolute,
            series: anime.series,
            season: anime.season,
            languages: anime.languages,
            subtitles: anime.subtitles,
            lyrics: value.lyrics,
            lyric_language: value.lyric_language,
            lyric_tracks: value.lyric_tracks,
            markers: value.markers,
            related: value
                .related
                .into_iter()
                .map(|r| CatalogRelated {
                    item: r.item.0.to_string(),
                    title: r.title,
                    video: r.video,
                    same_timeline: r.same_timeline,
                })
                .collect(),
        }
    }
}
