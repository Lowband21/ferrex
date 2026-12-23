//! A catalog session pins one verified content scope. The host checks its
//! own login and route generations before dispatch and again at completion.
//! No response here can create authority or prolong a login.

mod decode;
mod opening;
pub use management::*;
#[cfg(test)]
mod tests;
mod view;
pub use ferrex_api_types::api::types::catalog::{
    Credit, Outputs, Presentation, ScanReport, UploadInfo,
};
pub use opening::*;
pub use view::*;

use crate::{
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Refusal, id,
    },
    response::{self, ResponseError as Failure},
};
use ferrex_api_types::api::{routes::v1::catalog as route, types::catalog::*};
use std::{collections::HashSet, sync::Arc};

/// Required on every catalog request, including artwork and range reads.
pub fn catalog_version() -> (String, String) {
    (VERSION_HEADER.into(), VERSION.into())
}

#[derive(Clone)]
struct Authority {
    scope: Scope,
    libraries: HashSet<LibraryId>,
}
impl Authority {
    fn new(grant: &FeatureGrant) -> Result<Self, Refusal> {
        grant.validate()?;
        let libraries = grant
            .permitted_libraries
            .iter()
            .map(|v| id(v).map(LibraryId))
            .collect::<Result<HashSet<_>, _>>()?;
        if libraries.len() != grant.permitted_libraries.len() {
            return Err(Refusal::Invalid);
        }
        Ok(Self {
            scope: Scope {
                account_id: id(&grant.account_id)?,
                server_id: id(&grant.server_id)?,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
            },
            libraries,
        })
    }
    fn check(&self, current: &FeatureGrant) -> Result<(), Refusal> {
        let now = Self::new(current)?;
        if self.scope != now.scope || self.libraries != now.libraries {
            return Err(Refusal::Stale);
        }
        Ok(())
    }
}

/// Permitted directory bound to the scope that produced it.
#[derive(Clone)]
pub struct CatalogSession {
    authority: Arc<Authority>,
    libraries: Vec<CatalogLibrary>,
    controls: Option<LibraryControls>,
}

#[derive(Clone)]
enum Subject {
    Directory,
    Manage(LibraryAction),
    Page(PageRequest),
    Changes(ChangesRequest),
    Children(ChildrenRequest),
    Detail(ItemRef),
    Open(OpenRequest, ItemKind),
    Position(SavePosition),
}

/// Retain the original request so the decoder can check its exact subject,
/// cursor and limits before returning data or a continuation.
#[derive(Clone)]
pub struct CatalogCall {
    authority: Arc<Authority>,
    family: Option<LibraryFamily>,
    subject: Subject,
}

macro_rules! private_debug {
    ($($name:ty),+) => { $(impl std::fmt::Debug for $name {
        fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
            f.debug_struct(stringify!($name)).finish_non_exhaustive()
        }
    })+ };
}
private_debug!(
    CatalogCall,
    CatalogSession,
    OpenedCatalogItem,
    CatalogResource,
    CatalogAnswer,
    CatalogData
);

mod management;

impl CatalogCall {
    /// Start negotiation with the currently verified grant.
    pub fn directory(grant: &FeatureGrant) -> Result<Self, Refusal> {
        Ok(Self {
            authority: Arc::new(Authority::new(grant)?),
            family: None,
            subject: Subject::Directory,
        })
    }
    fn limit(&self) -> usize {
        match self.subject {
            Subject::Directory => MAX_DIRECTORY_BYTES,
            Subject::Open(_, _) => MAX_MANIFEST_BYTES,
            _ => MAX_PAGE_BYTES,
        }
    }
    /// Revalidate access before handing bounded request bytes to the host.
    pub fn request(
        &self,
        current: &FeatureGrant,
    ) -> Result<FeatureRequest, Refusal> {
        self.authority.check(current)?;
        let read = |path| FeatureRequest::post_read(path, self.limit());
        match &self.subject {
            Subject::Directory => Ok(FeatureRequest::new(
                FeatureMethod::Get,
                route::LIBRARIES,
                self.limit(),
            )),
            Subject::Manage(action) => {
                let mut request = read(route::MANAGE);
                request.read_only = matches!(
                    action,
                    LibraryAction::Folders { .. }
                        | LibraryAction::People { .. }
                );
                request.with_body(&ManageRequest {
                    expected: self.authority.scope.clone(),
                    action: action.clone(),
                })
            }
            Subject::Page(p) => read(route::PAGE).with_body(p),
            Subject::Changes(p) => read(route::CHANGES).with_body(p),
            Subject::Children(p) => read(route::CHILDREN).with_body(p),
            Subject::Detail(target) => read(route::DETAIL).with_body(target),
            // Opening allocates a stream lease. Automatic replay is unsafe.
            Subject::Open(p, _) => FeatureRequest::new(
                FeatureMethod::Post,
                route::OPEN,
                self.limit(),
            )
            .with_body(p),
            Subject::Position(command) => FeatureRequest::new(
                FeatureMethod::Post,
                route::POSITION,
                self.limit(),
            )
            .with_body(&ScopedPosition {
                expected: self.authority.scope.clone(),
                command: command.clone(),
            }),
        }
    }
}

impl CatalogSession {
    /// Read the directory while the host's access grant remains current.
    pub fn libraries(
        &self,
        current: &FeatureGrant,
    ) -> Result<Vec<CatalogFolder>, Refusal> {
        self.authority.check(current)?;
        Ok(self.libraries.iter().map(CatalogFolder::from).collect())
    }
    fn call(
        &self,
        library: LibraryId,
        subject: Subject,
    ) -> Result<CatalogCall, Refusal> {
        let family = self
            .libraries
            .iter()
            .find(|entry| entry.id == library && entry.enabled)
            .ok_or(Refusal::Stale)?
            .family;
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(family),
            subject,
        })
    }
    /// Begin a title snapshot. Follow its returned continuation to advance.
    pub fn page(
        &self,
        library: &str,
        limit: u16,
    ) -> Result<CatalogCall, Refusal> {
        let library = LibraryId(id(library)?);
        let p = PageRequest {
            library,
            limit,
            cursor: None,
        };
        if !p.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(library, Subject::Page(p))
    }
    /// Request invalidations since a committed publication revision.
    pub fn changes(
        &self,
        library: &str,
        after: i64,
    ) -> Result<CatalogCall, Refusal> {
        if after < 0 {
            return Err(Refusal::Invalid);
        }
        let library = LibraryId(id(library)?);
        self.call(
            library,
            Subject::Changes(ChangesRequest {
                library,
                after,
                limit: PAGE_LIMIT,
            }),
        )
    }
    /// Begin an ordered traversal, preserving repeated children.
    pub fn children(
        &self,
        parent: &CatalogTarget,
        scheme: String,
    ) -> Result<CatalogCall, Refusal> {
        let parent = parent.reference()?;
        let p = ChildrenRequest {
            parent,
            // Keep the hydrated title and artwork window bounded on phones.
            limit: if matches!(scheme.as_str(), "season" | "episode") {
                12
            } else {
                PAGE_LIMIT
            },
            scheme,
            cursor: None,
        };
        if !p.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(parent.library, Subject::Children(p))
    }
    /// Read artwork, credits and available choices for a target.
    pub fn detail(
        &self,
        target: &CatalogTarget,
    ) -> Result<CatalogCall, Refusal> {
        let target = target.reference()?;
        self.call(target.library, Subject::Detail(target))
    }
    /// Request a supported experience for a known, available item.
    pub fn open(
        &self,
        summary: &CatalogTitle,
        options: CatalogOptions,
    ) -> Result<CatalogCall, Refusal> {
        let target = summary.target.reference()?;
        let kind =
            ItemKind::from_code(&summary.kind).ok_or(Refusal::Unsupported)?;
        if !summary.available
            || !Content::ALL.iter().any(|&content| {
                options
                    .outputs
                    .select(kind, content, options.presentation)
                    .is_some()
            })
        {
            return Err(Refusal::Unsupported);
        }
        let edition = options
            .edition
            .as_deref()
            .map(id)
            .transpose()?
            .map(EditionId);
        let rendition = options
            .rendition
            .as_deref()
            .map(id)
            .transpose()?
            .map(RenditionId);
        let call = self.call(
            target.library,
            Subject::Open(
                OpenRequest {
                    target,
                    edition,
                    rendition,
                    presentation: options.presentation,
                    outputs: options.outputs,
                },
                kind,
            ),
        )?;
        if call.family != Some(kind.family()) {
            return Err(Refusal::Invalid);
        }
        Ok(call)
    }
}

/// A decoded response and its only valid continuation.
#[derive(Clone)]
pub struct CatalogAnswer {
    /// Validated response value.
    pub data: CatalogData,
    /// Request the following window under the same grant.
    pub next: Option<CatalogCall>,
}

/// The requested view or acknowledgement.
#[derive(Clone)]
pub enum CatalogData {
    /// A verified directory.
    Directory(CatalogSession),
    /// A scoped management response.
    Managed(CatalogManaged),
    /// A title window.
    Page(CatalogPage),
    /// An invalidation window.
    Changes(CatalogChanges),
    /// An ordering window.
    Children(CatalogChildren),
    /// One item's detail.
    Detail(CatalogDetail),
    /// An open plan.
    Opened(OpenedCatalogItem),
    /// A position acknowledgement.
    Receipt(CatalogReceipt),
}
