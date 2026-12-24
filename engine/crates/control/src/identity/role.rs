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
    ModelWrite,
    ConnectionWrite,
    UserAdmin,
    TokenAdmin,
    AuditRead,
}

impl Permission {
    pub const ALL: [Permission; 6] = [
        Permission::DataRead,
        Permission::ModelWrite,
        Permission::ConnectionWrite,
        Permission::UserAdmin,
        Permission::TokenAdmin,
        Permission::AuditRead,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::DataRead => "data:read",
            Permission::ModelWrite => "model:write",
            Permission::ConnectionWrite => "connection:write",
            Permission::UserAdmin => "user:admin",
            Permission::TokenAdmin => "token:admin",
            Permission::AuditRead => "audit:read",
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
            DataRead | ModelWrite | ConnectionWrite | UserAdmin | TokenAdmin | AuditRead,
        ) => true,
        (Role::Editor, DataRead | ModelWrite | ConnectionWrite) => true,
        (Role::Editor, UserAdmin | TokenAdmin | AuditRead) => false,
        (Role::Viewer, DataRead) => true,
        (Role::Viewer, ModelWrite | ConnectionWrite | UserAdmin | TokenAdmin | AuditRead) => false,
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
            ModelWrite,
            ConnectionWrite,
            UserAdmin,
            TokenAdmin,
            AuditRead,
        ];
        let want = |r: Role| -> Vec<Permission> {
            match r {
                Role::Admin => all.to_vec(),
                Role::Editor => vec![DataRead, ModelWrite, ConnectionWrite],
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
            ModelWrite,
            ConnectionWrite,
            UserAdmin,
            TokenAdmin,
            AuditRead,
        ]
        .iter()
        .map(|p| p.as_str())
        .collect();
        assert_eq!(
            got,
            [
                "data:read",
                "model:write",
                "connection:write",
                "user:admin",
                "token:admin",
                "audit:read"
            ]
        );
    }
}
