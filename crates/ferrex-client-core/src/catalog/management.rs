//! Owner actions are bound to the login that loaded the directory. The
//! server remains authoritative for both membership and general permissions.
use super::*;

/// Current account's management options. Empty when signed in for viewing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogControls {
    /// May create a watched private library at the configured server root.
    pub create: bool,
    /// May scan an owned library.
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
    /// Check whether this server understands the scoped management protocol.
    /// Older rehearsals can still serve earlier read-only clients.
    pub fn controls(
        &self,
        current: &FeatureGrant,
    ) -> Result<CatalogControls, Refusal> {
        self.authority.check(current)?;
        let controls = self.controls.as_ref().ok_or(Refusal::Unsupported)?;
        Ok(CatalogControls {
            create: controls.create,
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
            LibraryAction::Scan { library } => {
                c.scan && c.owned.contains(library)
            }
            LibraryAction::People { library, .. }
            | LibraryAction::Share { library, .. } => c.owned.contains(library),
        };
        if !supported {
            return Err(Refusal::Unsupported);
        }
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(LibraryFamily::PersonalVideos),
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
    /// Private by construction. Overlapping roots cannot belong to different audiences.
    pub fn create(
        &self,
        name: &str,
        roots: Vec<String>,
    ) -> Result<CatalogCall, Refusal> {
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
        self.manage(LibraryAction::Create {
            name: name.to_owned(),
            roots,
        })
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
            LibraryAction::Folders {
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
                next = Some(Subject::Manage(LibraryAction::Folders {
                    parent: parent.clone(),
                    after: previous.map(str::to_owned),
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
            LibraryAction::Create { name, .. },
            LibraryResult::Created { library },
        ) if !library.id.0.is_nil()
            && !authority.libraries.contains(&library.id)
            && &library.name == name
            && library.family == LibraryFamily::PersonalVideos
            && library.enabled
            && library.private =>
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
