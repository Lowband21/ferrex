use std::{collections::HashMap, fmt, sync::Arc};

use uuid::Uuid;

use crate::{
    database::repository_ports::rbac::RbacRepository,
    domain::users::rbac::{self, PermissionCategory},
    error::Result,
};

struct PermissionSeed {
    name: &'static str,
    category: PermissionCategory,
    description: &'static str,
}

/// Every permission that controls something, with what it allows.
const OFFERED: [PermissionSeed; 18] = [
    PermissionSeed {
        name: rbac::permissions::USERS_SHARE_WITH,
        category: PermissionCategory::Users,
        description: "See account names and choose who can access your collections and channels",
    },
    PermissionSeed {
        name: rbac::permissions::USERS_READ,
        category: PermissionCategory::Users,
        description: "See accounts, their sign-ins and which libraries they may see",
    },
    PermissionSeed {
        name: rbac::permissions::USERS_CREATE,
        category: PermissionCategory::Users,
        description: "Create accounts",
    },
    PermissionSeed {
        name: rbac::permissions::USERS_UPDATE,
        category: PermissionCategory::Users,
        description: "Change accounts and end their sign-ins",
    },
    PermissionSeed {
        name: rbac::permissions::USERS_DELETE,
        category: PermissionCategory::Users,
        description: "Delete accounts",
    },
    PermissionSeed {
        name: rbac::permissions::USERS_MANAGE_ROLES,
        category: PermissionCategory::Users,
        description: "Choose roles, permissions and library access for accounts",
    },
    PermissionSeed {
        name: rbac::permissions::LIBRARIES_CREATE,
        category: PermissionCategory::Libraries,
        description: "Add libraries",
    },
    PermissionSeed {
        name: rbac::permissions::LIBRARIES_UPDATE,
        category: PermissionCategory::Libraries,
        description: "Change libraries and their folders",
    },
    PermissionSeed {
        name: rbac::permissions::LIBRARIES_DELETE,
        category: PermissionCategory::Libraries,
        description: "Remove libraries, or empty them and scan them anew",
    },
    PermissionSeed {
        name: rbac::permissions::LIBRARIES_SCAN,
        category: PermissionCategory::Libraries,
        description: "Start and stop scans, and see how they go",
    },
    PermissionSeed {
        name: rbac::permissions::MEDIA_STREAM,
        category: PermissionCategory::Media,
        description: "Play films, episodes and personal videos",
    },
    PermissionSeed {
        name: rbac::permissions::SERVER_READ_SETTINGS,
        category: PermissionCategory::Server,
        description: "See server settings, how the server is, and who watches what",
    },
    PermissionSeed {
        name: rbac::permissions::SERVER_UPDATE_SETTINGS,
        category: PermissionCategory::Server,
        description: "Change server settings",
    },
    PermissionSeed {
        name: rbac::permissions::SERVER_READ_LOGS,
        category: PermissionCategory::Server,
        description: "Read the server's log and the record of changes",
    },
    PermissionSeed {
        name: rbac::permissions::SERVER_MANAGE_TASKS,
        category: PermissionCategory::Server,
        description: "Make backups, run jobs and tests, and stop what somebody watches",
    },
    PermissionSeed {
        name: rbac::permissions::SERVER_RESET_DATABASE,
        category: PermissionCategory::Server,
        description: "Erase accounts, libraries and media",
    },
    PermissionSeed {
        name: rbac::permissions::SYNC_CREATE,
        category: PermissionCategory::Sync,
        description: "Host watch parties",
    },
    PermissionSeed {
        name: rbac::permissions::SYNC_JOIN,
        category: PermissionCategory::Sync,
        description: "Join watch parties",
    },
];

/// The phone apps look for it before they show libraries to administrators.
/// The server never asks for it: what somebody may see is chosen for each
/// library.
const EXPECTED_BY_APPS: PermissionSeed = PermissionSeed {
    name: rbac::permissions::LIBRARIES_READ,
    category: PermissionCategory::Libraries,
    description: "See libraries",
};

/// Whether people can be given this permission. Others from older servers
/// stay valid where somebody has them, but control nothing.
pub fn is_offered(name: &str) -> bool {
    offered().any(|offered| offered == name)
}

/// The names of all permissions that people can be given.
pub fn offered() -> impl Iterator<Item = &'static str> {
    OFFERED.iter().map(|permission| permission.name)
}

pub struct RbacBootstrapService {
    repo: Arc<dyn RbacRepository>,
}

impl fmt::Debug for RbacBootstrapService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RbacBootstrapService")
            .field("repo", &"Arc<dyn RbacRepository>")
            .finish()
    }
}

impl RbacBootstrapService {
    pub fn new(repo: Arc<dyn RbacRepository>) -> Self {
        Self { repo }
    }

    pub async fn ensure_defaults(&self) -> Result<()> {
        let admin_role_id = Uuid::from_u128(1);
        let user_role_id = Uuid::from_u128(2);
        let guest_role_id = Uuid::from_u128(3);

        let roles = [
            (
                admin_role_id,
                rbac::roles::ADMIN,
                "Full system administrator with all permissions",
                true,
            ),
            (
                user_role_id,
                rbac::roles::USER,
                "Standard user with media access",
                true,
            ),
            (
                guest_role_id,
                rbac::roles::GUEST,
                "Limited guest access (no persistent data)",
                true,
            ),
        ];

        for (id, name, description, is_system) in roles {
            self.repo
                .upsert_role(id, name, description, is_system)
                .await?;
        }

        let mut permission_ids = HashMap::new();
        for perm in OFFERED.iter().chain([&EXPECTED_BY_APPS]) {
            let id = self
                .repo
                .upsert_permission(perm.name, perm.category, perm.description)
                .await?;
            permission_ids.insert(perm.name, id);
        }

        for &permission_id in permission_ids.values() {
            self.repo
                .assign_permission_to_role(admin_role_id, permission_id)
                .await?;
        }

        let user_defaults = [
            rbac::permissions::LIBRARIES_READ,
            rbac::permissions::MEDIA_STREAM,
            rbac::permissions::SYNC_CREATE,
            rbac::permissions::SYNC_JOIN,
        ];

        for perm_name in user_defaults.iter() {
            if let Some(&permission_id) = permission_ids.get(perm_name) {
                self.repo
                    .assign_permission_to_role(user_role_id, permission_id)
                    .await?;
            }
        }

        let guest_defaults = [
            rbac::permissions::LIBRARIES_READ,
            rbac::permissions::MEDIA_STREAM,
        ];

        for perm_name in guest_defaults.iter() {
            if let Some(&permission_id) = permission_ids.get(perm_name) {
                self.repo
                    .assign_permission_to_role(guest_role_id, permission_id)
                    .await?;
            }
        }

        Ok(())
    }
}
