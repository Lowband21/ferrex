//! One-shot operator actions. A matching success response confirms what the
//! route can attest. Roles, overrides, sessions and deletions also need a
//! read back. No credentials enter a draft, receipt or persisted command.
use super::*;
use ferrex_api_types::{
    api::types::{
        content_access::UpdateContentAccessRequest,
        users_admin::{CreateUserRequest, UpdateUserRequest},
    },
    types::LibraryId,
};

/// Editable non-secret user fields. An absent contact field preserves the
/// current value on update. An empty field clears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserFields {
    /// Required label.
    pub display_name: String,
    /// Optional contact address.
    pub email: Option<String>,
    /// Optional avatar field. The client does not dereference it.
    pub avatar_url: Option<String>,
    /// Desired sign-in access.
    pub active: bool,
}

/// A prepared, short-lived write. The host must release it after this
/// attempt and must never queue a password for a background retry.
pub struct OperatorAction {
    request: FeatureRequest,
    expected: Expected,
}

impl std::fmt::Debug for OperatorAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorAction")
            .field("method", &self.request.method)
            .finish_non_exhaustive()
    }
}

enum Expected {
    Created(String, UserFields),
    Updated(String, UserFields),
    Unit(String),
    Removed(String),
    Policy(LibraryAccess),
}

fn keys(values: &[String]) -> Result<Vec<Uuid>, Error> {
    if values.len() > WINDOW_MAX {
        return Err(Error::Invalid);
    }
    let mut values = values
        .iter()
        .map(|v| id(v))
        .collect::<Result<Vec<_>, _>>()?;
    values.sort();
    if values.windows(2).any(|p| p[0] == p[1]) {
        return Err(Error::Invalid);
    }
    Ok(values)
}

fn contact(value: &Option<String>, max: usize) -> bool {
    value
        .as_ref()
        .is_none_or(|s| s.len() <= max && !s.chars().any(char::is_control))
}

impl UserFields {
    fn validate(&self) -> Result<(), Error> {
        if !label(&self.display_name, 2048)
            || !contact(&self.email, 2048)
            || !contact(&self.avatar_url, 8192)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn matches(&self, user: &ManagedUser) -> bool {
        fn matches_field(
            expected: &Option<String>,
            actual: &Option<String>,
        ) -> bool {
            expected.as_deref().is_none_or(|s| {
                s.trim() == actual.as_deref().unwrap_or_default()
            })
        }
        self.active == user.active
            && self.display_name.trim() == user.display_name
            && matches_field(&self.email, &user.email)
            && matches_field(&self.avatar_url, &user.avatar_url)
    }
}

impl Administration {
    /// Server assigns its default role when the list is empty.
    pub fn create_user(
        &self,
        username: &str,
        fields: UserFields,
        roles: &[String],
        password: &str,
    ) -> Result<OperatorAction, Error> {
        self.require("users:create")?;
        if !roles.is_empty() {
            self.require("users:manage_roles")?;
        }
        fields.validate()?;
        // The server keeps names in small letters, and answers with them.
        let username = username.trim().to_lowercase();
        if !label(&username, 512) || !present(password, 4096) {
            return Err(Error::Invalid);
        }
        let input = CreateUserRequest {
            username: username.clone(),
            display_name: fields.display_name.trim().into(),
            password: password.into(),
            email: fields.email.clone(),
            avatar_url: fields.avatar_url.clone(),
            is_active: fields.active,
            role_ids: keys(roles)?,
        };
        Ok(OperatorAction {
            request: request(FeatureMethod::Post, users::COLLECTION)
                .with_body(&input)?,
            expected: Expected::Created(username, fields),
        })
    }

    /// Role changes use a separate action. A routine edit cannot clear the
    /// target's assignments or reset a password by accident.
    pub fn edit_user(
        &self,
        user: &str,
        fields: UserFields,
        new_password: Option<&str>,
    ) -> Result<OperatorAction, Error> {
        self.require("users:update")?;
        fields.validate()?;
        if id(user)? == self.actor && (!fields.active || new_password.is_some())
        {
            return Err(Error::Unsupported);
        }
        if let Some(password) = new_password {
            // No permission is enough to set the password of somebody else.
            if !self.rights.administrator {
                return Err(Error::Unsupported);
            }
            if !present(password, 4096) {
                return Err(Error::Invalid);
            }
        }
        let input = UpdateUserRequest {
            display_name: Some(fields.display_name.trim().into()),
            email: fields.email.clone(),
            avatar_url: fields.avatar_url.clone(),
            is_active: Some(fields.active),
            role_ids: None,
            new_password: new_password.map(str::to_owned),
        };
        Ok(OperatorAction {
            request: request(
                FeatureMethod::Put,
                &users::ITEM.replace("{id}", user),
            )
            .with_body(&input)?,
            expected: Expected::Updated(user.into(), fields),
        })
    }

    /// The authenticated operator cannot delete their own account.
    pub fn delete_user(&self, user: &str) -> Result<OperatorAction, Error> {
        self.require("users:delete")?;
        if id(user)? == self.actor {
            return Err(Error::Unsupported);
        }
        Ok(OperatorAction {
            request: request(
                FeatureMethod::Delete,
                &users::ITEM.replace("{id}", user),
            ),
            expected: Expected::Removed(user.into()),
        })
    }

    /// This endpoint takes the entire desired role ID array.
    pub fn assign(
        &self,
        user: &str,
        roles: &[String],
    ) -> Result<OperatorAction, Error> {
        self.require("users:manage_roles")?;
        self.access(user)?;
        let request = request(
            FeatureMethod::Put,
            &roles::USER_ROLES.replace("{id}", user),
        )
        .with_body(&keys(roles)?)?;
        Ok(OperatorAction {
            request,
            expected: Expected::Unit(user.into()),
        })
    }

    /// The override route requires the same user ID in both path and body.
    pub fn set_permission(
        &self,
        user: &str,
        permission: &str,
        granted: bool,
        reason: Option<&str>,
    ) -> Result<OperatorAction, Error> {
        self.require("users:manage_roles")?;
        self.access(user)?;
        if !label(permission, 256) || reason.is_some_and(|s| s.len() > 4096) {
            return Err(Error::Invalid);
        }
        #[derive(Serialize)]
        struct Change<'a> {
            user_id: Uuid,
            permission: &'a str,
            granted: bool,
            reason: Option<&'a str>,
        }
        let request = request(
            FeatureMethod::Post,
            &roles::OVERRIDE_PERMISSION.replace("{id}", user),
        )
        .with_body(&Change {
            user_id: id(user)?,
            permission,
            granted,
            reason,
        })?;
        Ok(OperatorAction {
            request,
            expected: Expected::Unit(user.into()),
        })
    }

    /// Account scope is encoded only in the target path. The last observed
    /// positive revision is required even for an empty explicit grant.
    pub fn set_policy(
        &self,
        access: LibraryAccess,
    ) -> Result<OperatorAction, Error> {
        self.require("users:manage_roles")?;
        let path = self.policy(&access.user)?.path;
        if access.revision < 1
            || access.revision == i64::MAX
            || access.all && !access.libraries.is_empty()
        {
            return Err(Error::Invalid);
        }
        let ids = keys(&access.libraries)?;
        if !access
            .libraries
            .iter()
            .all(|k| self.grant.permitted_libraries.contains(k))
        {
            return Err(Error::Stale);
        }
        let input = UpdateContentAccessRequest {
            expected_revision: access.revision,
            all_libraries: access.all,
            library_ids: ids.into_iter().map(LibraryId).collect(),
        };
        let mut expected = access;
        expected.libraries.sort();
        expected.revision += 1;
        Ok(OperatorAction {
            request: request(FeatureMethod::Put, &path).with_body(&input)?,
            expected: Expected::Policy(expected),
        })
    }

    /// Revoke one authentication session using the same path as its list.
    pub fn end_sign_in(
        &self,
        user: &str,
        session: &str,
    ) -> Result<OperatorAction, Error> {
        let list = self.sign_ins(user)?;
        if id(user)? != self.actor {
            self.require("users:update")?;
        }
        id(session)?;
        Ok(OperatorAction {
            request: request(
                FeatureMethod::Delete,
                &format!("{}/{session}", list.path),
            ),
            expected: Expected::Removed(user.into()),
        })
    }
}

impl OperatorAction {
    /// Send only within the ready interval that produced this action.
    pub fn request(&self) -> FeatureRequest {
        self.request.clone()
    }

    /// Return the target user ID only after the endpoint's exact receipt.
    /// This does not imply a fresh list or authorize another request.
    pub fn acknowledge(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<String, Refusal> {
        match &self.expected {
            Expected::Created(_, fields) | Expected::Updated(_, fields) => {
                let value: User =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                let row = value.project()?;
                let same = match &self.expected {
                    Expected::Created(username, _) => username == &row.username,
                    Expected::Updated(user, _) => user == &row.id,
                    _ => false,
                };
                if !same || !fields.matches(&row) {
                    return Err(Refusal::Malformed);
                }
                Ok(row.id)
            }
            Expected::Unit(user) => {
                unit(status, retry_after, body)?;
                Ok(user.clone())
            }
            Expected::Removed(user) => {
                no_content(status, retry_after, body)?;
                Ok(user.clone())
            }
            Expected::Policy(access) => {
                let p: AccountContentPolicy =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                let mut libraries = p
                    .library_ids
                    .into_iter()
                    .map(|i| i.0.to_string())
                    .collect::<Vec<_>>();
                libraries.sort();
                if p.account_id.to_string() != access.user
                    || p.revision != access.revision
                    || p.all_libraries != access.all
                    || libraries != access.libraries
                {
                    return Err(Refusal::Malformed);
                }
                Ok(access.user.clone())
            }
        }
    }
}
