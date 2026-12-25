//! Administration requests are capabilities obtained from a fresh,
//! owner-matched permissions answer. Only server-confirmed rights enter
//! this object. Each route still performs its own permission check.
use super::*;
mod configuration;
pub mod scans;
mod security;
mod write;
pub use configuration::{LibraryOperation, LibrarySettings, ManagedLibrary};
use ferrex_api_types::api::{
    routes::v1::admin, types::content_access::AccountContentPolicy,
};
pub use security::{PasswordRules, PinRules, SecurityRules, TrustRules};
pub use write::{OperatorAction, UserFields};

/// Bound to one verified full session. Acquire a new handle for each page
/// visit or mutation. Never reuse it across a permissions change.
#[derive(Debug, Clone)]
pub struct Administration {
    actor: Uuid,
    rights: AccountRights,
    grant: FeatureGrant,
}

/// A row from the operator's view of the account directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedUser {
    /// Immutable server identity. Never select a user by display name.
    pub id: String,
    /// Login name.
    pub username: String,
    /// Editable label.
    pub display_name: String,
    /// Contact field on the administration form.
    pub email: Option<String>,
    /// Server field only. Never treated here as an image request.
    pub avatar_url: Option<String>,
    /// Whether this account can sign in.
    pub active: bool,
    /// Names of assigned roles.
    pub roles: Vec<String>,
    /// Server version hint for detecting a changed draft.
    pub updated_at: i64,
    /// Authentication sessions, distinct from device registrations.
    pub session_count: u32,
}

/// One bounded result. Until complete, absence is not authoritative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedUsersPage {
    /// Page in server order.
    pub users: Vec<ManagedUser>,
    /// Every row in the reported total has been received exactly once.
    pub complete: bool,
}

/// A role the operator may assign.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedRole {
    /// Role identifier for assignment.
    pub id: String,
    /// Stable role name.
    pub name: String,
    /// Human-readable purpose, if supplied.
    pub summary: Option<String>,
    /// Permissions conferred by this role.
    pub permissions: Vec<String>,
}

/// An entry in the permission catalog.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PermissionInfo {
    /// Server permission key.
    pub name: String,
    /// Server-defined grouping.
    pub category: String,
    /// Text for the administrator.
    pub description: Option<String>,
}

/// Effective permissions of the target. Explicit denials remain distinct
/// from permissions that the server did not list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAccess {
    /// The queried user.
    pub user: String,
    /// The target has the administrator role.
    pub administrator: bool,
    /// Role assignment, by ID.
    pub roles: Vec<String>,
    /// Sorted explicitly granted permission keys.
    pub granted: Vec<String>,
    /// Sorted explicitly denied permission keys.
    pub denied: Vec<String>,
}

/// An administrator's view of a user's library grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryAccess {
    /// The target account. This is never the acting administrator's grant.
    pub user: String,
    /// Optimistic concurrency token.
    pub revision: i64,
    /// All libraries including future libraries.
    pub all: bool,
    /// Sorted explicit selection. An empty selection with all=false
    /// intentionally grants no libraries.
    pub libraries: Vec<String>,
}

#[derive(Deserialize)]
struct User {
    id: Uuid,
    username: String,
    display_name: String,
    email: Option<String>,
    avatar_url: Option<String>,
    is_active: bool,
    roles: Vec<String>,
    updated_at: i64,
    session_count: u32,
}

fn distinct_labels(keys: &[String]) -> bool {
    let mut seen = HashSet::new();
    keys.len() <= WINDOW_MAX
        && keys.iter().all(|k| label(k, 256) && seen.insert(k))
}

impl User {
    fn project(self) -> Result<ManagedUser, Refusal> {
        if self.id.is_nil()
            || !label(&self.username, 512)
            || self.display_name.len() > 2048
            || self.email.as_ref().is_some_and(|s| s.len() > 2048)
            || self.avatar_url.as_ref().is_some_and(|s| s.len() > 8192)
            || !distinct_labels(&self.roles)
        {
            return Err(Refusal::Malformed);
        }
        Ok(ManagedUser {
            id: self.id.to_string(),
            username: self.username,
            display_name: self.display_name,
            active: self.is_active,
            roles: self.roles,
            email: self.email,
            avatar_url: self.avatar_url,
            updated_at: self.updated_at,
            session_count: self.session_count,
        })
    }
}

/// The host owns the transport loop. This cursor stores only the observed
/// total and IDs, and advances only after validating the entire next page.
#[derive(Debug, Default)]
struct UsersCursor {
    pages: usize,
    total: Option<usize>,
    seen: HashSet<Uuid>,
}

/// A single directory read scoped by the operator's rights.
#[derive(Debug)]
pub struct UserDirectory(UsersCursor);

impl UserDirectory {
    fn complete(&self) -> bool {
        self.0.total == Some(self.0.seen.len())
    }

    /// Request the next window, including inactive accounts.
    pub fn request(&self) -> Result<FeatureRequest, Error> {
        if self.complete() {
            return Err(Error::Stale);
        }
        Ok(request(FeatureMethod::Get, users::COLLECTION)
            .parameter("include_inactive", true)
            .parameter("limit", WINDOW_MAX)
            .parameter("offset", self.0.seen.len()))
    }

    /// Reject a skipped, repeated, incomplete or changing directory.
    pub fn accept(
        &mut self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ManagedUsersPage, Refusal> {
        #[derive(Deserialize)]
        struct Page {
            total: usize,
            offset: usize,
            limit: usize,
            users: Vec<User>,
        }
        let p: Page = response::decode(status, retry_after, body, MAX_BYTES)?;
        // Match the bounded directory walk used for collections. Never let
        // an untrusted total force unbounded reads or a partial publication.
        const MAX_PAGES: usize = 100;
        if p.total > WINDOW_MAX * MAX_PAGES
            || (self.0.pages + 1 >= MAX_PAGES
                && p.offset.saturating_add(p.users.len()) < p.total)
        {
            return Err(Refusal::TooLarge);
        }
        if self.complete()
            || p.offset != self.0.seen.len()
            || p.limit != WINDOW_MAX
            || p.users.len() > p.limit
            || p.users.len() > p.total.saturating_sub(p.offset)
            || self.0.total.is_some_and(|total| total != p.total)
            || (p.users.is_empty() && p.offset != p.total)
        {
            return Err(Refusal::Malformed);
        }
        let mut ids = HashSet::new();
        let users = p
            .users
            .into_iter()
            .map(|row| {
                if self.0.seen.contains(&row.id) || !ids.insert(row.id) {
                    return Err(Refusal::Malformed);
                }
                row.project()
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.0.total = Some(p.total);
        self.0.pages += 1;
        self.0.seen.extend(ids);
        Ok(ManagedUsersPage {
            users,
            complete: self.complete(),
        })
    }
}

impl AccountClient {
    /// Derive administration only from this account's verified full login.
    pub fn administration(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Administration, Refusal> {
        let rights = self.decode_permissions(status, retry_after, body)?;
        if !self.full {
            return Err(Refusal::Forbidden);
        }
        Ok(Administration {
            actor: self.account,
            rights,
            grant: self.grant.clone(),
        })
    }
}

impl Administration {
    /// Effective menu rights for the current login.
    pub fn rights(&self) -> AccountRights {
        self.rights.clone()
    }

    fn require(&self, key: &str) -> Result<(), Error> {
        if self.rights.allows(key) {
            Ok(())
        } else {
            Err(Error::Unsupported)
        }
    }

    /// Only administrators change, sign out or delete an administrator.
    pub fn may_touch(&self, target: &UserAccess) -> bool {
        self.rights.administrator || !target.administrator
    }

    /// Whether they may give this role to an account, or take it away. There
    /// is no target before the account is created.
    pub fn may_turn(
        &self,
        role: &ManagedRole,
        target: Option<&UserAccess>,
    ) -> bool {
        if let Some(target) = target {
            if !self.may_touch(target) {
                return false;
            }
            if target.roles.contains(&role.id) {
                // Nobody takes a role from themselves.
                return target.user != self.actor.to_string();
            }
        } else if role.name == "user" {
            // Whoever may create accounts may create ordinary ones.
            return true;
        }
        // Nobody gives a right that they do not have.
        let gains =
            |key: &&String| target.is_none_or(|t| !t.granted.contains(*key));
        self.rights.administrator
            || role.name != ADMIN
                && role
                    .permissions
                    .iter()
                    .filter(gains)
                    .all(|key| self.rights.allows(key))
    }

    /// Whoever may see accounts sees them all.
    pub fn users(&self) -> Result<UserDirectory, Error> {
        self.require("users:read")?;
        Ok(UserDirectory(UsersCursor::default()))
    }

    /// Available role assignments.
    pub fn roles(&self) -> Result<FeatureRequest, Error> {
        self.require("users:manage_roles")?;
        Ok(request(FeatureMethod::Get, roles::LIST))
    }

    /// The role object is flattened into the permissions row by the handler.
    pub fn decode_roles(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ManagedRole>, Refusal> {
        self.roles().map_err(|_| Refusal::Forbidden)?;
        #[derive(Deserialize)]
        struct Entry {
            id: Uuid,
            name: String,
            description: Option<String>,
            permissions: Vec<String>,
        }
        #[derive(Deserialize)]
        struct List {
            roles: Vec<Entry>,
        }
        let list: List =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        if list.roles.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        list.roles
            .into_iter()
            .map(|r| {
                if r.id.is_nil()
                    || !ids.insert(r.id)
                    || !label(&r.name, 256)
                    || !names.insert(r.name.clone())
                    || !distinct_labels(&r.permissions)
                {
                    return Err(Refusal::Malformed);
                }
                Ok(ManagedRole {
                    id: r.id.to_string(),
                    name: r.name,
                    summary: r.description,
                    permissions: r.permissions,
                })
            })
            .collect()
    }

    /// Catalog of valid overrides.
    pub fn catalog(&self) -> Result<FeatureRequest, Error> {
        self.require("users:manage_roles")?;
        Ok(request(FeatureMethod::Get, roles::PERMISSIONS))
    }

    /// Reject duplicate or empty override keys.
    pub fn decode_catalog(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<PermissionInfo>, Refusal> {
        self.catalog().map_err(|_| Refusal::Forbidden)?;
        let list: Vec<PermissionInfo> =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let mut seen = HashSet::new();
        if list.len() > WINDOW_MAX
            || !list.iter().all(|p| {
                label(&p.name, 256)
                    && label(&p.category, 256)
                    && seen.insert(&p.name)
            })
        {
            return Err(Refusal::Malformed);
        }
        Ok(list)
    }

    /// Target permissions, never substituted for the actor's rights.
    pub fn access(&self, user: &str) -> Result<FeatureRequest, Error> {
        if id(user)? != self.actor {
            self.require("users:read")?;
        }
        Ok(request(
            FeatureMethod::Get,
            &roles::USER_PERMISSIONS.replace("{id}", user),
        ))
    }

    /// Confirm which user the role IDs belong to.
    pub fn decode_access(
        &self,
        user: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<UserAccess, Refusal> {
        self.access(user).map_err(|_| Refusal::Forbidden)?;
        let reply: Permissions =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        reply.validate(user)?;
        let administrator = reply.roles.iter().any(|r| r.name == ADMIN);
        let mut roles = reply
            .roles
            .into_iter()
            .map(|r| r.id.to_string())
            .collect::<Vec<_>>();
        roles.sort();
        let mut granted = Vec::new();
        let mut denied = Vec::new();
        for (k, on) in reply.permissions {
            if on {
                granted.push(k);
            } else {
                denied.push(k);
            }
        }
        Ok(UserAccess {
            user: user.into(),
            administrator,
            roles,
            granted,
            denied,
        })
    }

    /// Get the current revision before presenting a content policy.
    pub fn policy(&self, user: &str) -> Result<FeatureRequest, Error> {
        self.require("users:read")?;
        id(user)?;
        Ok(request(
            FeatureMethod::Get,
            &format!("{}/{user}/content-access", admin::USERS),
        ))
    }

    /// Never silently drop hidden libraries from the target's policy.
    pub fn decode_policy(
        &self,
        user: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<LibraryAccess, Refusal> {
        self.policy(user).map_err(|_| Refusal::Forbidden)?;
        let p: AccountContentPolicy =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if p.account_id.to_string() != user {
            return Err(Refusal::Forbidden);
        }
        let mut libraries = p
            .library_ids
            .into_iter()
            .map(|i| i.0.to_string())
            .collect::<Vec<_>>();
        if p.revision < 1
            || libraries.len() > WINDOW_MAX
            || (p.all_libraries && !libraries.is_empty())
        {
            return Err(Refusal::Malformed);
        }
        libraries.sort();
        if libraries.windows(2).any(|p| p[0] == p[1])
            || libraries.iter().any(|s| id(s).is_err())
        {
            return Err(Refusal::Malformed);
        }
        if !libraries
            .iter()
            .all(|s| self.grant.permitted_libraries.contains(s))
        {
            return Err(Refusal::Forbidden);
        }
        Ok(LibraryAccess {
            user: user.into(),
            revision: p.revision,
            all: p.all_libraries,
            libraries,
        })
    }

    /// Use the self-service path for this account and the administrator
    /// route only for other accounts.
    pub fn sign_ins(&self, user: &str) -> Result<FeatureRequest, Error> {
        let path = if id(user)? == self.actor {
            SESSIONS.into()
        } else {
            self.require("users:read")?;
            admin::USER_SESSIONS.replace("{id}", user)
        };
        Ok(request(FeatureMethod::Get, &path))
    }

    /// Only the administrator endpoint returns a success envelope.
    pub fn decode_sign_ins(
        &self,
        user: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<SignInRecord>, Refusal> {
        self.sign_ins(user).map_err(|_| Refusal::Forbidden)?;
        let account = id(user).map_err(|_| Refusal::Malformed)?;
        if account == self.actor {
            return sessions(account, status, retry_after, body);
        }
        project_sessions(
            account,
            response::decode(status, retry_after, body, MAX_BYTES)?,
        )
    }
}
