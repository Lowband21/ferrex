//! Owner actions are bound to the login that loaded the directory. The
//! server remains authoritative for both membership and general permissions.
use super::*;

/// Current account's management options. Empty when signed in for viewing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogControls {
    /// Visible Films and Series libraries with anime matching enabled.
    pub anime_profiles: Vec<String>,
    /// May create a watched private library at the configured server root.
    pub create: bool,
    /// Server-approved ordinary library families.
    pub presets: Vec<String>,
    /// Maximum validity for a new offline copy. Zero disables the action.
    pub offline_days: u8,
    /// This login may request device copies of profile videos.
    pub profile_downloads: bool,
    /// A full login may save and reopen an ordered queue.
    pub resume_queue: bool,
    /// May scan a visible ordinary library or an owned private library.
    pub scan: bool,
    /// Enabled private libraries this login can manage.
    pub owned: Vec<String>,
}

/// A safe directory name, relative to the returned parent.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogSource {
    /// One component, never a local absolute path.
    pub name: String,
    /// A parent of another library can be explored but cannot be selected.
    pub selectable: bool,
}

/// One candidate returned to the library owner.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogRecipient {
    /// Canonical account UUID.
    pub account_id: String,
    /// Unique account name on this server.
    pub username: String,
    /// Observed policy revision to compare at mutation time.
    pub revision: i64,
    /// The library owner has offered access.
    pub shared: bool,
    /// The account's ordinary content policy also permits this library.
    pub eligible: bool,
}

/// Acknowledgement or window for a single owner request.
#[derive(Clone, PartialEq, Eq)]
pub enum CatalogManaged {
    /// One directory under the server's media root.
    Folders {
        /// Requested parent relative to the server root.
        parent: String,
        /// Names in server order.
        entries: Vec<CatalogSource>,
    },
    /// Refresh the ordinary access lease before opening this library.
    Created {
        /// Assigned identity. This acknowledgement does not grant access.
        library: String,
    },
    /// Result of a manual scan.
    Scanned {
        /// The scanned library.
        library: String,
        /// Scan totals.
        report: ScanReport,
    },
    /// Review an exact name or a page of accounts and grants.
    People {
        /// The managed library.
        library: String,
        /// Account names and access.
        entries: Vec<CatalogRecipient>,
    },
    /// Refresh the list after an acknowledged change.
    Shared {
        /// The managed library.
        library: String,
        /// Account whose membership changed.
        account_id: String,
        /// New membership.
        shared: bool,
    },
}
private_debug!(CatalogSource, CatalogRecipient, CatalogManaged);

fn component(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value.len() <= 255
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_control)
}
fn relative(value: &str) -> bool {
    value.len() <= 4096 && value.split('/').all(component)
}

impl CatalogSession {
    /// Only a full membership on a mixed library. Conventional video
    /// libraries have their own watched status routes.
    pub fn can_mark_video(
        &self,
        grant: &FeatureGrant,
        title: &CatalogTitle,
    ) -> bool {
        self.authority.check(grant).is_ok()
            && self.controls.as_ref().is_some_and(|c| c.video_watch)
            && matches!(
                title.kind.as_str(),
                "film.movie" | "tv.series" | "tv.season" | "tv.episode"
            )
            && title.target.reference().ok().is_some_and(|target| {
                self.libraries.iter().any(|l| {
                    l.enabled
                        && !l.private
                        && l.family == LibraryFamily::MixedVideo
                        && l.id == target.library
                })
            })
    }

    /// Only send an artwork filter to a host that supports it.
    pub fn artwork_filter(&self, grant: &FeatureGrant) -> bool {
        self.authority.check(grant).is_ok()
            && self.controls.as_ref().is_some_and(|c| c.artwork_filter)
    }

    /// Older hosts and limited sessions do not offer cover editing.
    pub fn can_edit_music_covers(
        &self,
        grant: &FeatureGrant,
        title: &CatalogTitle,
    ) -> bool {
        self.authority.check(grant).is_ok()
            && self.controls.as_ref().is_some_and(|c| c.edit_music_covers)
            && matches!(title.kind.as_str(), "music.release" | "music.artist")
            && title.target.reference().ok().is_some_and(|target| {
                self.libraries.iter().any(|l| {
                    l.enabled
                        && !l.private
                        && l.family == LibraryFamily::Music
                        && l.id == target.library
                })
            })
    }

    /// Check whether this server understands the scoped management protocol.
    /// Older rehearsals can still serve earlier read-only clients.
    pub fn controls(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogControls, Refusal> {
        self.authority.check(current)?;
        let controls = self.controls.as_ref().ok_or(Refusal::Unsupported)?;
        Ok(CatalogControls {
            anime_profiles: controls
                .anime_profiles
                .iter()
                .map(|id| id.0.to_string())
                .collect(),
            create: controls.create,
            offline_days: controls.offline_days,
            profile_downloads: controls.profile_downloads,
            resume_queue: controls.resume_queue,
            presets: controls
                .presets
                .iter()
                .map(|f| f.code().to_owned())
                .collect(),
            scan: controls.scan,
            owned: controls.owned.iter().map(|v| v.0.to_string()).collect(),
        })
    }

    fn manage(&self, action: LibraryAction) -> Result<CatalogCall, Refusal> {
        let c = self.controls.as_ref().ok_or(Refusal::Unsupported)?;
        let supported = match &action {
            LibraryAction::Folders { .. } | LibraryAction::Create { .. } => {
                c.create
            }
            LibraryAction::Sources { family, .. }
            | LibraryAction::Add { family, .. } => c.presets.contains(family),
            LibraryAction::Scan { library } => {
                c.scan
                    && (c.owned.contains(library)
                        || self.libraries.iter().any(|l| {
                            l.id == *library
                                && l.enabled
                                && !l.private
                                && matches!(
                                    l.family,
                                    LibraryFamily::Music
                                        | LibraryFamily::MixedVideo
                                )
                        }))
            }
            LibraryAction::People { library, .. }
            | LibraryAction::Share { library, .. } => c.owned.contains(library),
        };
        if !supported {
            return Err(Refusal::Unsupported);
        }
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: match &action {
                LibraryAction::Sources { family, .. }
                | LibraryAction::Add { family, .. } => Some(*family),
                LibraryAction::Scan { library } => self
                    .libraries
                    .iter()
                    .find(|l| l.id == *library)
                    .map(|l| l.family),
                _ => Some(LibraryFamily::PersonalVideos),
            },
            subject: Subject::Manage(action),
        })
    }

    /// Start at the media root with the empty parent.
    pub fn folders(&self, parent: &str) -> Result<CatalogCall, Refusal> {
        if !parent.is_empty() && !relative(parent) {
            return Err(Refusal::Invalid);
        }
        self.manage(LibraryAction::Folders {
            parent: parent.to_owned(),
            after: None,
        })
    }
    /// Browse only the source approved for this library type.
    pub fn sources(
        &self,
        family: &str,
        parent: &str,
    ) -> Result<CatalogCall, Refusal> {
        if !parent.is_empty() && !relative(parent) {
            return Err(Refusal::Invalid);
        }
        let family =
            LibraryFamily::from_code(family).ok_or(Refusal::Unsupported)?;
        if family == LibraryFamily::PersonalVideos {
            return self.folders(parent);
        }
        self.manage(LibraryAction::Sources {
            family,
            parent: parent.to_owned(),
            after: None,
        })
    }

    /// Private by construction. Overlapping roots cannot belong to different audiences.
    pub fn create(
        &self,
        name: &str,
        roots: Vec<String>,
    ) -> Result<CatalogCall, Refusal> {
        self.add(LibraryFamily::PersonalVideos.code(), name, roots)
    }

    /// Submit a library using an advertised preset and its source folders.
    pub fn add(
        &self,
        family: &str,
        name: &str,
        roots: Vec<String>,
    ) -> Result<CatalogCall, Refusal> {
        let family =
            LibraryFamily::from_code(family).ok_or(Refusal::Unsupported)?;
        let name = name.trim();
        if name.is_empty()
            || name.len() > 255
            || name.chars().any(char::is_control)
            || !(1..=64).contains(&roots.len())
            || roots.iter().any(|r| !relative(r))
            || roots.iter().enumerate().any(|(i, a)| {
                roots.iter().enumerate().any(|(j, b)| {
                    i != j
                        && (a == b
                            || a.strip_prefix(b)
                                .is_some_and(|rest| rest.starts_with('/')))
                })
            })
        {
            return Err(Refusal::Invalid);
        }
        let name = name.to_owned();
        if family == LibraryFamily::PersonalVideos {
            self.manage(LibraryAction::Create { name, roots })
        } else {
            self.manage(LibraryAction::Add {
                family,
                name,
                roots,
            })
        }
    }
    /// Start a manual scan for the selected library.
    pub fn scan(&self, library: &str) -> Result<CatalogCall, Refusal> {
        self.manage(LibraryAction::Scan {
            library: LibraryId(id(library)?),
        })
    }
    /// Blank lists visible recipients. Otherwise search an exact username.
    pub fn people(
        &self,
        library: &str,
        username: &str,
    ) -> Result<CatalogCall, Refusal> {
        let username = username.trim();
        if username.len() > 128 || username.chars().any(char::is_control) {
            return Err(Refusal::Invalid);
        }
        self.manage(LibraryAction::People {
            library: LibraryId(id(library)?),
            username: username.into(),
            after: None,
        })
    }
    /// Issue exactly the reviewed change. Reject an ineligible grant locally.
    pub fn share(
        &self,
        library: &str,
        recipient: &CatalogRecipient,
        shared: bool,
    ) -> Result<CatalogCall, Refusal> {
        let account_id = id(&recipient.account_id)?;
        if self.authority.scope.account_id == account_id
            || recipient.revision <= 0
            || recipient.shared == shared
            || (shared && !recipient.eligible)
        {
            return Err(Refusal::Invalid);
        }
        self.manage(LibraryAction::Share {
            library: LibraryId(id(library)?),
            account_id,
            shared,
            revision: recipient.revision,
        })
    }
}

pub(super) fn decode(
    authority: &Authority,
    request: &LibraryAction,
    answer: LibraryResult,
) -> Result<(CatalogManaged, Option<Subject>), Failure> {
    let mut next = None;
    let value = match (request, answer) {
        (
            LibraryAction::Sources {
                parent: expected,
                after,
                ..
            }
            | LibraryAction::Folders {
                parent: expected,
                after,
            },
            LibraryResult::Folders {
                parent,
                entries,
                more,
            },
        ) if expected == &parent => {
            let mut previous = after.as_deref();
            if entries.len() > usize::from(PAGE_LIMIT)
                || (more && entries.is_empty())
            {
                return Err(Failure::Malformed);
            }
            for row in &entries {
                if !component(&row.name)
                    || previous.is_some_and(|prev| prev >= row.name.as_str())
                {
                    return Err(Failure::Malformed);
                }
                previous = Some(&row.name);
            }
            if more {
                let parent = parent.clone();
                let after = previous.map(str::to_owned);
                next = Some(Subject::Manage(match request {
                    LibraryAction::Sources { family, .. } => {
                        LibraryAction::Sources {
                            family: *family,
                            parent,
                            after,
                        }
                    }
                    _ => LibraryAction::Folders { parent, after },
                }))
            }
            CatalogManaged::Folders {
                parent,
                entries: entries
                    .into_iter()
                    .map(|row| CatalogSource {
                        name: row.name,
                        selectable: row.selectable,
                    })
                    .collect(),
            }
        }
        (
            LibraryAction::Create { name, .. }
            | LibraryAction::Add { name, .. },
            LibraryResult::Created { library },
        ) if !library.id.0.is_nil()
            && !authority.libraries.contains(&library.id)
            && &library.name == name
            && library.family
                == match request {
                    LibraryAction::Add { family, .. } => *family,
                    _ => LibraryFamily::PersonalVideos,
                }
            && library.enabled
            && library.private == library.family.private_by_default() =>
        {
            CatalogManaged::Created {
                library: library.id.0.to_string(),
            }
        }
        (
            LibraryAction::Scan { library: expected },
            LibraryResult::Scanned { library, report },
        ) if *expected == library => CatalogManaged::Scanned {
            library: library.0.to_string(),
            report,
        },
        (
            LibraryAction::People {
                library: expected,
                username,
                after,
            },
            LibraryResult::People {
                library,
                entries,
                more,
            },
        ) if *expected == library => {
            let mut previous = after.as_deref();
            let mut ids = HashSet::new();
            if entries.len() > usize::from(PAGE_LIMIT)
                || (more && entries.is_empty())
            {
                return Err(Failure::Malformed);
            }
            for row in &entries {
                if row.account_id.is_nil()
                    || row.account_id == authority.scope.account_id
                    || !ids.insert(row.account_id)
                    || row.revision <= 0
                    || row.username.trim().is_empty()
                    || row.username.len() > 128
                    || row.username.chars().any(char::is_control)
                    || (!username.is_empty()
                        && !row.username.eq_ignore_ascii_case(username))
                    || previous
                        .is_some_and(|prev| prev >= row.username.as_str())
                {
                    return Err(Failure::Malformed);
                }
                previous = Some(&row.username);
            }
            if more {
                next = Some(Subject::Manage(LibraryAction::People {
                    library,
                    username: username.clone(),
                    after: previous.map(str::to_owned),
                }))
            }
            CatalogManaged::People {
                library: library.0.to_string(),
                entries: entries
                    .into_iter()
                    .map(|row| CatalogRecipient {
                        account_id: row.account_id.to_string(),
                        username: row.username,
                        revision: row.revision,
                        shared: row.shared,
                        eligible: row.eligible,
                    })
                    .collect(),
            }
        }
        (
            LibraryAction::Share {
                library,
                account_id,
                shared,
                ..
            },
            LibraryResult::Shared(command),
        ) if *library == command.library
            && *account_id == command.account_id
            && *shared == command.shared =>
        {
            CatalogManaged::Shared {
                library: library.0.to_string(),
                account_id: account_id.to_string(),
                shared: *shared,
            }
        }
        _ => return Err(Failure::Malformed),
    };
    Ok((value, next))
}
