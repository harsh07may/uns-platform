//! Three roles, and the permissions each one grants.
//!
//! Permissions are `resource:action` strings, MaestroHub's scheme, so a fourth
//! role is a new arm here and never a schema change. The mapping lives in code
//! rather than in the database: a role an operator could edit is a role whose
//! meaning a test cannot pin.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Everything, including people and API tokens.
    Admin,
    /// Configures what the platform collects and how it is modelled.
    Editor,
    /// Reads.
    Viewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Editor => "editor",
            Role::Viewer => "viewer",
        }
    }

    /// Exactly the stored spelling. "Admin" is not a role: a value that only
    /// almost matches is a bug somewhere, and guessing would hide it.
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "admin" => Some(Role::Admin),
            "editor" => Some(Role::Editor),
            "viewer" => Some(Role::Viewer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    DataRead,
    LineWrite,
    ConnectionWrite,
    UserAdmin,
    TokenAdmin,
    AuditRead,
    StorageWrite,
    AlarmAcknowledge,
    /// A file with everything in it, the passwords of devices too.
    BackupAdmin,
}

impl Permission {
    pub const ALL: [Permission; 9] = [
        Permission::DataRead,
        Permission::LineWrite,
        Permission::ConnectionWrite,
        Permission::UserAdmin,
        Permission::TokenAdmin,
        Permission::AuditRead,
        Permission::StorageWrite,
        Permission::AlarmAcknowledge,
        Permission::BackupAdmin,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::DataRead => "data:read",
            Permission::LineWrite => "line:write",
            Permission::ConnectionWrite => "connection:write",
            Permission::UserAdmin => "user:admin",
            Permission::TokenAdmin => "token:admin",
            Permission::AuditRead => "audit:read",
            Permission::StorageWrite => "storage:write",
            Permission::AlarmAcknowledge => "alarm:acknowledge",
            Permission::BackupAdmin => "backup:admin",
        }
    }
}

/// Every pair is spelled out, with no wildcard arm for `Admin`: a new
/// permission does not compile until each role has been decided for it.
pub fn grants(role: Role, p: Permission) -> bool {
    use Permission::*;
    match (role, p) {
        (
            Role::Admin,
            DataRead | LineWrite | ConnectionWrite | UserAdmin | TokenAdmin | AuditRead
            | StorageWrite | AlarmAcknowledge | BackupAdmin,
        ) => true,
        (Role::Editor, DataRead | LineWrite | ConnectionWrite | AlarmAcknowledge) => true,
        (Role::Editor, UserAdmin | TokenAdmin | AuditRead | StorageWrite | BackupAdmin) => false,
        (Role::Viewer, DataRead) => true,
        (
            Role::Viewer,
            LineWrite | ConnectionWrite | UserAdmin | TokenAdmin | AuditRead | StorageWrite
            | AlarmAcknowledge | BackupAdmin,
        ) => false,
    }
}

/// What `/v1/me` reports, in `Permission::ALL` order.
pub fn permissions(role: Role) -> Vec<Permission> {
    Permission::ALL
        .into_iter()
        .filter(|p| grants(role, *p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_role_holds_exactly_its_permissions() {
        use Permission::*;
        let all = [
            DataRead,
            LineWrite,
            ConnectionWrite,
            UserAdmin,
            TokenAdmin,
            AuditRead,
            StorageWrite,
            AlarmAcknowledge,
            BackupAdmin,
        ];
        let want = |r: Role| -> Vec<Permission> {
            match r {
                Role::Admin => all.to_vec(),
                Role::Editor => vec![DataRead, LineWrite, ConnectionWrite, AlarmAcknowledge],
                Role::Viewer => vec![DataRead],
            }
        };
        for r in [Role::Admin, Role::Editor, Role::Viewer] {
            for p in all {
                assert_eq!(grants(r, p), want(r).contains(&p), "{r:?} / {p:?}");
            }
            assert_eq!(permissions(r), want(r));
        }
    }

    #[test]
    fn role_names_round_trip_and_nothing_else_parses() {
        for r in [Role::Admin, Role::Editor, Role::Viewer] {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        for bad in ["", "Admin", "root", "admin "] {
            assert_eq!(Role::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn permission_strings_are_resource_colon_action() {
        use Permission::*;
        let got: Vec<&str> = [
            DataRead,
            LineWrite,
            ConnectionWrite,
            UserAdmin,
            TokenAdmin,
            AuditRead,
            StorageWrite,
        ]
        .iter()
        .map(|p| p.as_str())
        .collect();
        assert_eq!(
            got,
            [
                "data:read",
                "line:write",
                "connection:write",
                "user:admin",
                "token:admin",
                "audit:read",
                "storage:write"
            ]
        );
    }
}
