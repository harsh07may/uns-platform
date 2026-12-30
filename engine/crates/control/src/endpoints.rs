//! Every `/v1` endpoint, in one table: what it is called, where it belongs,
//! who may use it and what it does.
//!
//! The router, the check in front of each handler and the description served at
//! `/v1/openapi.json` are all made from it, so an endpoint cannot exist without
//! saying who may call it, and the description cannot fall behind.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{self, MethodRouter};
use axum::Router;

use crate::alarms::http as alarms;
use crate::backup::http as backup;
use crate::bundle::http as bundle;
use crate::connections::http as connections;
use crate::http::{self as data, AppState};
use crate::identity::role::Permission;
use crate::identity::{admin, authenticate, http as identity, require};
use crate::integrations::http as integrations;
use crate::{chart, lines, openapi, runtimes, storage};

/// The most a file of a setup may be. `deploy/web/nginx.conf` says the same.
const LARGE_BODY: usize = 20 * 1024 * 1024;

/// The part of the product an endpoint belongs to. The console uses the same
/// words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Connections,
    Lines,
    Alarms,
    Integrations,
    Data,
    Access,
    System,
}

impl Label {
    pub const ALL: [Label; 7] = [
        Label::Connections,
        Label::Lines,
        Label::Alarms,
        Label::Integrations,
        Label::Data,
        Label::Access,
        Label::System,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Label::Connections => "Connections",
            Label::Lines => "Lines",
            Label::Alarms => "Alarms",
            Label::Integrations => "Integrations",
            Label::Data => "Data",
            Label::Access => "Access",
            Label::System => "System",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Label::Connections => "The devices that are read, and what is read from each.",
            Label::Lines => "What signals mean: the names, units and places they have in the tree.",
            Label::Alarms => "What is wrong and what was, and the rules that say so.",
            Label::Integrations => "The systems that data is sent to, and what is sent to each.",
            Label::Data => "Current values and stored history.",
            Label::Access => "Signing in, people and API tokens.",
            Label::System => "The programs behind it, and who did what.",
        }
    }
}

/// Who may call an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Anybody: it is how somebody signs in, or out.
    Open,
    SignedIn,
    Needs(Permission),
}

pub struct Endpoint {
    pub label: Label,
    pub method: &'static str,
    pub path: &'static str,
    pub access: Access,
    pub summary: &'static str,
    /// What may follow the `?`: a name, and what it does.
    pub query: &'static [(&'static str, &'static str)],
    /// A body it accepts.
    pub example: Option<&'static str>,
    handler: MethodRouter<Arc<AppState>>,
}

impl Endpoint {
    fn query(mut self, query: &'static [(&'static str, &'static str)]) -> Self {
        self.query = query;
        self
    }

    fn example(mut self, body: &'static str) -> Self {
        self.example = Some(body);
        self
    }

    /// Takes a body of up to [`LARGE_BODY`], where others stop at the server's
    /// ordinary limit.
    fn large(mut self) -> Self {
        self.handler = self.handler.layer(DefaultBodyLimit::max(LARGE_BODY));
        self
    }
}

/// `get(Label, "/v1/…", access, "What it does", handler)`, for each method.
macro_rules! methods {
    ($($name:ident $method:literal),*) => {$(
        fn $name<H, T>(
            label: Label,
            path: &'static str,
            access: Access,
            summary: &'static str,
            handler: H,
        ) -> Endpoint
        where
            H: axum::handler::Handler<T, Arc<AppState>>,
            T: 'static,
        {
            Endpoint {
                label, method: $method, path, access, summary,
                query: &[], example: None, handler: routing::$name(handler),
            }
        }
    )*};
}
methods!(get "get", post "post", put "put", patch "patch", delete "delete");

pub fn all() -> Vec<Endpoint> {
    use Access::{Needs, Open, SignedIn};
    use Label::{Access as People, Alarms, Connections, Data, Integrations, Lines, System};
    use Permission::{
        AlarmAcknowledge, AuditRead, BackupAdmin, ConnectionWrite, DataRead, LineWrite,
        StorageWrite, TokenAdmin, UserAdmin,
    };

    const CONFIRM: &[(&str, &str)] = &[(
        "confirm",
        "`true` to go ahead although a running line loses signals",
    )];

    vec![
        get(Connections, "/v1/connections", Needs(DataRead), "List the devices and how each is doing", connections::list),
        post(Connections, "/v1/connections", Needs(ConnectionWrite), "Add a device", connections::create)
            .example(include_str!("examples/connection.json")),
        get(Connections, "/v1/connections/{id}", Needs(DataRead), "One device, with its signals", connections::get),
        put(Connections, "/v1/connections/{id}", Needs(ConnectionWrite), "Change a device", connections::update)
            .query(CONFIRM)
            .example(r#"{"version": 1, "name": "Press 1", "enabled": false}"#),
        delete(Connections, "/v1/connections/{id}", Needs(ConnectionWrite), "Delete a device; its history stays", connections::delete)
            .query(CONFIRM),
        post(Connections, "/v1/connections:test", Needs(ConnectionWrite), "Try a device without saving it", connections::test)
            .example(include_str!("examples/device.json")),
        post(Connections, "/v1/connections:browse", Needs(ConnectionWrite), "List what a device has to read", connections::browse)
            .example(include_str!("examples/device.json")),

        get(Lines, "/v1/lines", Needs(DataRead), "List the lines: what each should run and what it runs", lines::list),
        post(Lines, "/v1/lines:validate", Needs(LineWrite), "Check a line without storing it", lines::validate)
            .example(include_str!("examples/line.json")),
        post(Lines, "/v1/lines/revisions", Needs(LineWrite), "Store a line without starting it", lines::store_draft)
            .example(include_str!("examples/line.json")),
        get(Lines, "/v1/lines/revisions/{revision}", Needs(DataRead), "One revision of a line, as it was stored", lines::get),
        delete(Lines, "/v1/lines/revisions/{revision}", Needs(LineWrite), "Delete a revision that was never started", lines::delete),
        post(Lines, "/v1/lines/revisions/{revision}/activate", Needs(LineWrite), "Start a revision in place of the one that runs", lines::activate),

        get(Alarms, "/v1/alarms", Needs(DataRead), "What is wrong now, or what was", alarms::list)
            .query(&[
                ("open", "`true` for what is on or not acknowledged; the others are for the history"),
                ("from", "RFC 3339; on at this time or later"),
                ("to", "RFC 3339; on at this time or earlier"),
                ("about", "`machines` for alarms of tags, `platform` for those of devices and services"),
                ("subject", "one tag, in full"),
                ("device", "one device, by its id"),
                ("before", "an alarm's id, for the ones older than it"),
            ]),
        post(Alarms, "/v1/alarms/{id}/acknowledge", Needs(AlarmAcknowledge), "Say that you have seen an alarm", alarms::acknowledge)
            .example(r#"{"comment": "The belt is being changed"}"#),
        post(Alarms, "/v1/alarms:acknowledge", Needs(AlarmAcknowledge), "The same for several at once", alarms::acknowledge_many)
            .example(r#"{"ids": [12, 13]}"#),
        get(Alarms, "/v1/alarm-rules", Needs(DataRead), "List what is an alarm", alarms::list_rules),
        post(Alarms, "/v1/alarm-rules", Needs(LineWrite), "Make something an alarm", alarms::create_rule)
            .example(r#"{"kind": "above", "tag": "plant-1/hall-1/line-2/oven/state/temperature", "limit_value": 80, "deadband": 2, "delay_s": 10, "severity": "critical"}"#),
        get(Alarms, "/v1/alarm-rules/{id}", Needs(DataRead), "One alarm rule", alarms::get_rule),
        put(Alarms, "/v1/alarm-rules/{id}", Needs(LineWrite), "Change an alarm rule, or turn it off", alarms::update_rule)
            .example(r#"{"version": 1, "limit_value": 85}"#),
        delete(Alarms, "/v1/alarm-rules/{id}", Needs(LineWrite), "Delete an alarm rule; its alarms stay in the history", alarms::delete_rule),
        get(Alarms, "/v1/code-tables", Needs(DataRead), "List what the codes of the machines mean", alarms::list_code_tables),
        post(Alarms, "/v1/code-tables", Needs(LineWrite), "Say what the codes of a machine mean", alarms::create_code_table)
            .example(include_str!("examples/code-table.json")),
        get(Alarms, "/v1/code-tables/{id}", Needs(DataRead), "One list of codes", alarms::get_code_table),
        put(Alarms, "/v1/code-tables/{id}", Needs(LineWrite), "Change a list of codes", alarms::update_code_table)
            .example(r#"{"version": 1, "name": "Ovens"}"#),
        delete(Alarms, "/v1/code-tables/{id}", Needs(LineWrite), "Delete a list of codes that no rule uses", alarms::delete_code_table),

        get(Integrations, "/v1/destinations", Needs(DataRead), "List the systems data can be sent to", integrations::list_destinations),
        post(Integrations, "/v1/destinations", Needs(ConnectionWrite), "Add a destination", integrations::create_destination)
            .example(include_str!("examples/destination.json")),
        get(Integrations, "/v1/destinations/{id}", Needs(DataRead), "One destination", integrations::get_destination),
        put(Integrations, "/v1/destinations/{id}", Needs(ConnectionWrite), "Change a destination", integrations::update_destination)
            .example(r#"{"version": 1, "name": "Reports"}"#),
        delete(Integrations, "/v1/destinations/{id}", Needs(ConnectionWrite), "Delete a destination", integrations::delete_destination)
            .query(&[("confirm", "`true` to delete the routes that send to it as well")]),
        post(Integrations, "/v1/destinations:test", Needs(ConnectionWrite), "Try a destination without saving it", integrations::test_destination)
            .example(r#"{"kind": "webhook", "settings": {"url": "https://hooks.example.com/values"}}"#),
        get(Integrations, "/v1/routes", Needs(DataRead), "List what is sent where, and how each is doing", integrations::list_routes),
        post(Integrations, "/v1/routes", Needs(ConnectionWrite), "Send part of the tree to a destination", integrations::create_route)
            .example(r#"{"name": "Hall 1 to reports", "destination_id": 1, "filter": "plant-1/hall-1/#", "format": "flat", "batch_size": 100, "interval_ms": 1000}"#),
        get(Integrations, "/v1/routes/{id}", Needs(DataRead), "One route", integrations::get_route),
        put(Integrations, "/v1/routes/{id}", Needs(ConnectionWrite), "Change a route, or turn it off", integrations::update_route)
            .example(r#"{"version": 1, "enabled": false}"#),
        delete(Integrations, "/v1/routes/{id}", Needs(ConnectionWrite), "Delete a route, with what it has not sent yet", integrations::delete_route),

        get(Data, "/v1/overview", Needs(DataRead), "The tree with its newest values, and how fresh they are", data::overview),
        get(Data, "/v1/history", Needs(DataRead), "Stored values of one topic", data::history)
            .query(&[
                ("topic", "the topic, in full; required"),
                ("from", "RFC 3339; an hour before `to` if left out"),
                ("to", "RFC 3339; now if left out"),
                ("limit", "at most this many values, up to 5000"),
            ]),
        get(Data, "/v1/history/hourly", Needs(DataRead), "One topic hour by hour, also after its values were deleted", data::hourly)
            .query(&[
                ("topic", "the topic, in full; required"),
                ("from", "RFC 3339; a week before `to` if left out"),
                ("to", "RFC 3339; now if left out"),
                ("limit", "at most this many hours, up to 5000"),
            ]),
        get(Data, "/v1/history/chart", Needs(DataRead), "One topic in at most a few hundred points, for a chart", chart::chart)
            .query(&[
                ("topic", "the topic, in full; required"),
                ("from", "RFC 3339; an hour before `to` if left out"),
                ("to", "RFC 3339; now if left out"),
            ]),
        get(Data, "/v1/storage", Needs(DataRead), "How long values are kept, and how much there is", storage::get),
        put(Data, "/v1/storage", Needs(StorageWrite), "Keep values for this many days, or with `null` for good", storage::put)
            .query(&[("confirm", "`true` to go ahead although stored values are deleted")])
            .example(r#"{"keep_days": 365}"#),

        get(People, "/v1/setup", Open, "Whether the first administrator is still to be made", identity::get_setup),
        post(People, "/v1/setup", Open, "Make the first administrator; works once", identity::post_setup)
            .example(r#"{"email": "first@example.com", "name": "First", "password": "at least twelve characters"}"#),
        post(People, "/v1/session", Open, "Sign in", identity::post_session)
            .example(r#"{"email": "first@example.com", "password": "at least twelve characters"}"#),
        delete(People, "/v1/session", Open, "Sign out", identity::delete_session),
        get(People, "/v1/me", SignedIn, "Who is asking, and what they may do", identity::get_me),
        get(People, "/v1/users", Needs(UserAdmin), "List the people", admin::list_users),
        post(People, "/v1/users", Needs(UserAdmin), "Add a person", admin::create_user)
            .example(r#"{"email": "ada@example.com", "name": "Ada", "role": "editor", "password": "a temporary password"}"#),
        patch(People, "/v1/users/{id}", Needs(UserAdmin), "Change a person's name or role, or shut them out", admin::update_user)
            .example(r#"{"role": "viewer", "disabled": false}"#),
        post(People, "/v1/users/{id}/password", SignedIn, "Change your own password, or as an administrator anybody's", admin::set_password)
            .example(r#"{"current": "the old password", "password": "at least twelve characters"}"#),
        get(People, "/v1/tokens", Needs(TokenAdmin), "List the API tokens", admin::list_tokens),
        post(People, "/v1/tokens", Needs(TokenAdmin), "Make an API token; it is shown once", admin::create_token)
            .example(r#"{"name": "reporting", "role": "viewer"}"#),
        delete(People, "/v1/tokens/{id}", Needs(TokenAdmin), "Revoke an API token", admin::revoke_token),

        get(System, "/v1/backup", Needs(BackupAdmin), "When the last backup was made", backup::last),
        post(System, "/v1/backup", Needs(BackupAdmin), "Make a backup: the whole install but the stored values, encrypted", backup::create)
            .example(r#"{"passphrase": "at least twelve characters"}"#),
        post(System, "/v1/backup:restore", Open, "Put a backup into an install with nothing in it", backup::restore),
        get(System, "/v1/bundle", Needs(ConnectionWrite), "Take the setup out as one file, without any password", bundle::export)
            .query(&[("what", "any of `connections`, `lines`, `integrations` and `alarms`, with commas; all when left out")]),
        post(System, "/v1/bundle:check", Needs(ConnectionWrite), "Say what a file of a setup would change here", bundle::check)
            .large()
            .example(include_str!("examples/bundle.json")),
        post(System, "/v1/bundle:import", Needs(ConnectionWrite), "Bring in what was chosen from a file of a setup; nothing is deleted", bundle::import)
            .large()
            .example(include_str!("examples/bundle-import.json")),
        get(System, "/v1/runtimes", Needs(DataRead), "The programs that read the devices, and whether they keep up", runtimes::list),
        get(System, "/v1/audit", Needs(AuditRead), "Who changed what, newest first", admin::list_audit)
            .query(&[
                ("limit", "at most this many entries, up to 500"),
                ("before", "an entry's id, for the ones older than it"),
            ]),
        get(System, "/v1/openapi.json", SignedIn, "This description", openapi::serve),
    ]
}

/// The routes, each behind the check its entry asks for.
pub fn routes(state: &Arc<AppState>) -> Router<Arc<AppState>> {
    all().into_iter().fold(Router::new(), |router, e| {
        let check = middleware::from_fn_with_state((Arc::clone(state), e.access), check);
        router.route(e.path, e.handler.route_layer(check))
    })
}

/// Lets a request through to its handler with who is asking attached, for the
/// handler to take as a [`crate::identity::Principal`].
async fn check(
    State((s, access)): State<(Arc<AppState>, Access)>,
    mut request: Request,
    next: Next,
) -> Response {
    if access != Access::Open {
        let who = match authenticate(request.headers(), &s).await {
            Ok(p) => p,
            Err(refused) => return refused,
        };
        if let Access::Needs(permission) = access {
            if let Err(refused) = require(&who, permission) {
                return refused;
            }
        }
        request.extensions_mut().insert(who);
    }
    next.run(request).await.into_response()
}
