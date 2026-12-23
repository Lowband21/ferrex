//! One scoped request handle drives both native clients. Derive remote
//! records against the Rust projections so mismatches fail at build time.
use ferrex_client_core::{
    ResponseError,
    catalog::{
        CatalogCall, CatalogChanges, CatalogChildren, CatalogChoice,
        CatalogControls, CatalogData, CatalogDetail, CatalogFolder,
        CatalogImage, CatalogInvalidation, CatalogLocation, CatalogManaged,
        CatalogOptions, CatalogPage, CatalogPart, CatalogPlacement,
        CatalogPlan, CatalogPlayback, CatalogReceipt, CatalogRecipient,
        CatalogResource, CatalogSession, CatalogSource, CatalogTarget,
        CatalogTimeline, CatalogTitle, Credit, OpenedCatalogItem, Outputs,
        Presentation, ScanReport, UploadInfo, catalog_version,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentId,
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct CatalogPlayback {
    pub part: String,
    pub video: bool,
    pub duration_ms: Option<u64>,
    pub resume_ms: Option<u64>,
    pub revision: i64,
}

#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn catalog_range(
    first: u64,
    last: u64,
    status: u16,
    version: String,
    content_range: String,
    media_type: String,
    count: u64,
) -> Result<u64, FeatureRequestError> {
    ferrex_client_core::catalog::catalog_range(
        first,
        last,
        status,
        &version,
        &content_range,
        &media_type,
        count,
    )
}

#[uniffi::remote(Record)]
pub struct CatalogControls {
    pub create: bool,
    pub scan: bool,
    pub owned: Vec<String>,
}
#[uniffi::remote(Record)]
pub struct CatalogSource {
    pub name: String,
    pub selectable: bool,
}
#[uniffi::remote(Record)]
pub struct CatalogRecipient {
    pub account_id: String,
    pub username: String,
    pub revision: i64,
    pub shared: bool,
    pub eligible: bool,
}
#[uniffi::remote(Record)]
pub struct ScanReport {
    pub inspected: u64,
    pub published: u64,
    pub unchanged: u64,
    pub unavailable: u64,
    pub quarantined: u64,
    pub warnings: u64,
}
#[uniffi::remote(Enum)]
pub enum CatalogManaged {
    Folders {
        parent: String,
        entries: Vec<CatalogSource>,
    },
    Created {
        library: String,
    },
    Scanned {
        library: String,
        report: ScanReport,
    },
    People {
        library: String,
        entries: Vec<CatalogRecipient>,
    },
    Shared {
        library: String,
        account_id: String,
        shared: bool,
    },
}

#[uniffi::remote(Record)]
pub struct Credit {
    pub role: String,
    pub name: String,
}

#[uniffi::remote(Record)]
pub struct UploadInfo {
    pub site: String,
    pub external_id: String,
    pub channel_id: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_position: Option<i32>,
}

#[uniffi::remote(Record)]
pub struct Outputs {
    pub audio: bool,
    pub video: bool,
    pub visualization: bool,
    pub pages: bool,
    pub text: bool,
    pub image: bool,
}

#[uniffi::remote(Enum)]
pub enum Presentation {
    Automatic,
    Audio,
    Video,
    Visualize,
    Read,
    View,
}

#[uniffi::remote(Record)]
pub struct CatalogFolder {
    pub id: String,
    pub name: String,
    pub family: String,
    pub is_private: bool,
    pub enabled: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogTarget {
    pub library: String,
    pub item: String,
}

#[uniffi::remote(Record)]
pub struct CatalogTitle {
    pub target: CatalogTarget,
    pub kind: String,
    pub title: String,
    pub revision: i64,
    pub available: bool,
    pub cover_path: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CatalogPage {
    pub library: String,
    pub revision: i64,
    pub titles: Vec<CatalogTitle>,
}

#[uniffi::remote(Record)]
pub struct CatalogInvalidation {
    pub target: CatalogTarget,
    pub revision: i64,
    pub removed: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogChanges {
    pub library: String,
    pub head: i64,
    pub through: i64,
    pub reset: bool,
    pub entries: Vec<CatalogInvalidation>,
}

#[uniffi::remote(Record)]
pub struct CatalogPlacement {
    pub id: String,
    pub child: CatalogTarget,
    pub edition: Option<String>,
    pub position: u32,
}

#[uniffi::remote(Record)]
pub struct CatalogChildren {
    pub parent: CatalogTarget,
    pub scheme: String,
    pub revision: i64,
    pub entries: Vec<CatalogPlacement>,
    pub page: Option<CatalogPage>,
}

#[uniffi::remote(Record)]
pub struct CatalogChoice {
    pub edition: String,
    pub rendition: String,
    pub label: Option<String>,
    pub content: String,
    pub available: bool,
    pub playable: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogImage {
    pub slot: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[uniffi::remote(Record)]
pub struct CatalogDetail {
    pub summary: CatalogTitle,
    pub orderings: Vec<String>,
    pub choices: Vec<CatalogChoice>,
    pub credits: Vec<Credit>,
    pub more_credits: bool,
    pub artwork: Vec<CatalogImage>,
    pub uploaded: Option<UploadInfo>,
    pub published_on: Option<String>,
    pub album: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CatalogReceipt {
    pub operation_id: String,
    pub revision: i64,
}

#[uniffi::remote(Record)]
pub struct CatalogOptions {
    pub outputs: Outputs,
    pub presentation: Presentation,
    pub edition: Option<String>,
    pub rendition: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum CatalogLocation {
    Time {
        part: String,
        offset_ms: u64,
    },
    Page {
        part: String,
        page: u32,
        within_page_ppm: u32,
    },
    Text {
        part: String,
        fragment: Option<String>,
        progression_ppm: u32,
    },
}

#[uniffi::remote(Record)]
pub struct CatalogPlan {
    pub target: CatalogTarget,
    pub edition: String,
    pub rendition: String,
    pub manifest_revision: i64,
    pub content: String,
    pub presentation: Presentation,
    pub part_count: u32,
    pub film_ticket: bool,
    pub position_revision: i64,
    pub resume: Option<CatalogLocation>,
}

#[uniffi::remote(Record)]
pub struct CatalogPart {
    pub id: String,
    pub asset: String,
    pub asset_revision: i64,
    pub duration_ms: Option<u64>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub shared_ordinal: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct CatalogResource {
    pub path: String,
    pub lease_header: String,
    pub lease_value: String,
    pub expires_ms: i64,
}

#[uniffi::remote(Record)]
pub struct CatalogTimeline {
    pub source_start_ms: u64,
    pub source_end_ms: Option<u64>,
    pub resume_source_ms: Option<u64>,
    pub shared_file: bool,
    pub audio: bool,
    pub video_surface: bool,
    pub visualize: bool,
}

#[derive(Debug, uniffi::Object)]
pub struct CatalogRequestHandle(CatalogCall);
#[derive(Debug, uniffi::Object)]
pub struct CatalogSessionHandle(CatalogSession);
#[derive(Debug, uniffi::Object)]
pub struct CatalogPlanHandle(OpenedCatalogItem);

#[derive(Debug, uniffi::Record)]
pub struct CatalogDispatch {
    pub version_header: String,
    pub version: String,
    pub request: FeatureRequest,
}
#[derive(Debug, uniffi::Enum)]
pub enum CatalogValue {
    Directory { session: Arc<CatalogSessionHandle> },
    Managed { result: CatalogManaged },
    Page { page: CatalogPage },
    Changes { changes: CatalogChanges },
    Children { children: CatalogChildren },
    Detail { detail: CatalogDetail },
    Opened { plan: Arc<CatalogPlanHandle> },
    Receipt { receipt: CatalogReceipt },
}
#[derive(Debug, uniffi::Record)]
pub struct CatalogResult {
    pub value: CatalogValue,
    pub next: Option<Arc<CatalogRequestHandle>>,
}

fn handle(call: CatalogCall) -> Arc<CatalogRequestHandle> {
    Arc::new(CatalogRequestHandle(call))
}
#[uniffi::export]
impl CatalogRequestHandle {
    #[uniffi::constructor]
    pub fn directory(
        grant: FeatureGrant,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        CatalogCall::directory(&grant).map(handle)
    }
    pub fn request(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogDispatch, FeatureRequestError> {
        let (version_header, version) = catalog_version();
        Ok(CatalogDispatch {
            version_header,
            version,
            request: self.0.request(&current)?,
        })
    }
    pub fn decode(
        &self,
        current: FeatureGrant,
        now_ms: i64,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<CatalogResult, ResponseError> {
        let answer = self.0.decode(
            &current,
            now_ms,
            status,
            retry_after.as_deref(),
            &body,
        )?;
        let value = match answer.data {
            CatalogData::Directory(session) => CatalogValue::Directory {
                session: Arc::new(CatalogSessionHandle(session)),
            },
            CatalogData::Managed(result) => CatalogValue::Managed { result },
            CatalogData::Page(page) => CatalogValue::Page { page },
            CatalogData::Changes(changes) => CatalogValue::Changes { changes },
            CatalogData::Children(children) => {
                CatalogValue::Children { children }
            }
            CatalogData::Detail(detail) => CatalogValue::Detail { detail },
            CatalogData::Opened(plan) => CatalogValue::Opened {
                plan: Arc::new(CatalogPlanHandle(plan)),
            },
            CatalogData::Receipt(receipt) => CatalogValue::Receipt { receipt },
        };
        Ok(CatalogResult {
            value,
            next: answer.next.map(handle),
        })
    }
}

#[uniffi::export]
impl CatalogSessionHandle {
    pub fn reference(
        &self,
        current: FeatureGrant,
        title: CatalogTitle,
    ) -> Result<ContentId, FeatureRequestError> {
        self.0.reference(&current, &title)
    }
    pub fn play(
        &self,
        detail: CatalogDetail,
        rendition: Option<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.play(&detail, rendition.as_deref()).map(handle)
    }
    pub fn cover(
        &self,
        title: CatalogTitle,
        current: FeatureGrant,
    ) -> Result<String, FeatureRequestError> {
        self.0.cover(&title, &current)
    }
    pub fn controls(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogControls, FeatureRequestError> {
        self.0.controls(&current)
    }
    pub fn folders(
        &self,
        parent: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.folders(&parent).map(handle)
    }
    pub fn create(
        &self,
        name: String,
        roots: Vec<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.create(&name, roots).map(handle)
    }
    pub fn scan(
        &self,
        library: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.scan(&library).map(handle)
    }
    pub fn people(
        &self,
        library: String,
        username: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.people(&library, &username).map(handle)
    }
    pub fn share(
        &self,
        library: String,
        recipient: CatalogRecipient,
        shared: bool,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.share(&library, &recipient, shared).map(handle)
    }
    pub fn libraries(
        &self,
        current: FeatureGrant,
    ) -> Result<Vec<CatalogFolder>, FeatureRequestError> {
        self.0.libraries(&current)
    }
    pub fn page(
        &self,
        library: String,
        limit: u16,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.page(&library, limit).map(handle)
    }
    pub fn changes(
        &self,
        library: String,
        after: i64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.changes(&library, after).map(handle)
    }
    pub fn children(
        &self,
        parent: CatalogTarget,
        scheme: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.children(&parent, scheme).map(handle)
    }
    pub fn detail(
        &self,
        target: CatalogTarget,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.detail(&target).map(handle)
    }
    pub fn open(
        &self,
        summary: CatalogTitle,
        options: CatalogOptions,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.open(&summary, options).map(handle)
    }
}

#[uniffi::export]
impl CatalogPlanHandle {
    pub fn playback(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogPlayback, FeatureRequestError> {
        self.0.playback(&current)
    }
    pub fn save_time(
        &self,
        current: FeatureGrant,
        operation_id: String,
        expected_revision: i64,
        source_ms: u64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .save_time(&current, &operation_id, expected_revision, source_ms)
            .map(handle)
    }
    pub fn summary(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogPlan, FeatureRequestError> {
        self.0.summary(&current)
    }
    pub fn parts(
        &self,
        current: FeatureGrant,
        start: u32,
        count: u32,
    ) -> Result<Vec<CatalogPart>, FeatureRequestError> {
        self.0.parts(&current, start, count)
    }
    pub fn resource(
        &self,
        current: FeatureGrant,
        part: String,
        now_ms: i64,
    ) -> Result<CatalogResource, FeatureRequestError> {
        self.0.resource(&current, &part, now_ms)
    }
    pub fn timeline(
        &self,
        current: FeatureGrant,
        part: String,
    ) -> Result<CatalogTimeline, FeatureRequestError> {
        self.0.timeline(&current, &part)
    }
    pub fn time_location(
        &self,
        current: FeatureGrant,
        part: String,
        source_ms: u64,
    ) -> Result<CatalogLocation, FeatureRequestError> {
        self.0.time_location(&current, &part, source_ms)
    }
    pub fn position(
        &self,
        operation_id: String,
        expected_revision: i64,
        location: CatalogLocation,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .position(&operation_id, expected_revision, location)
            .map(handle)
    }
}
