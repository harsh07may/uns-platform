//! The API described as OpenAPI 3.1, from the table of endpoints.

use axum::Json;
use serde_json::{json, Map, Value};

use crate::endpoints::{self, Access, Endpoint, Label};
use crate::identity::role::{grants, Role};

pub async fn serve() -> Json<Value> {
    Json(document(&endpoints::all()))
}

pub fn document(endpoints: &[Endpoint]) -> Value {
    let mut paths: Map<String, Value> = Map::new();
    for e in endpoints {
        paths.entry(e.path).or_insert_with(|| json!({}))[e.method] = operation(e);
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "UNS platform",
            "version": "v1",
            "description": "Send an API token as a bearer token. A refusal is \
                            `{\"error\": …}`, with `problems` where there are several.",
        },
        "tags": Label::ALL.map(|l| json!({ "name": l.name(), "description": l.about() })),
        "paths": paths,
        "components": { "securitySchemes": {
            "token": { "type": "http", "scheme": "bearer" },
            "session": { "type": "apiKey", "in": "cookie", "name": crate::identity::cookie::NAME },
        }},
    })
}

fn operation(e: &Endpoint) -> Value {
    let in_path = e
        .path
        .split('/')
        .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
        .map(|name| json!({ "name": name, "in": "path", "required": true, "schema": { "type": "string" } }));
    let in_query = e.query.iter().map(|(name, about)| {
        json!({ "name": name, "in": "query", "description": about, "schema": { "type": "string" } })
    });
    let mut out = json!({
        "tags": [e.label.name()],
        "summary": e.summary,
        "parameters": in_path.chain(in_query).collect::<Vec<_>>(),
        "responses": {
            "2XX": { "description": "Done" },
            "4XX": { "description": "Refused, and `error` says why" },
        },
        "security": match e.access {
            Access::Open => json!([]),
            _ => json!([{ "token": [] }, { "session": [] }]),
        },
    });
    let may = |role: &Role| match e.access {
        Access::Needs(permission) => grants(*role, permission),
        _ => true,
    };
    if e.access != Access::Open {
        let roles = [Role::Viewer, Role::Editor, Role::Admin];
        out["x-roles"] = roles
            .iter()
            .filter(|r| may(r))
            .map(|r| r.as_str())
            .collect();
    }
    if let Some(example) = e.example {
        let example: Value = serde_json::from_str(example).expect("an example is JSON");
        out["requestBody"] = json!({
            "required": true,
            "content": { "application/json": { "example": example } },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_endpoint_is_described_once_under_its_label() {
        let all = endpoints::all();
        let doc = document(&all);
        let described: usize = doc["paths"]
            .as_object()
            .unwrap()
            .values()
            .map(|p| p.as_object().unwrap().len())
            .sum();
        assert_eq!(
            described,
            all.len(),
            "two endpoints share a method and path"
        );

        let tags: BTreeSet<&str> = doc["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for e in &all {
            let op = &doc["paths"][e.path][e.method];
            assert!(tags.contains(op["tags"][0].as_str().unwrap()), "{}", e.path);
            assert!(e.path.starts_with("/v1/"), "{}", e.path);
        }
    }

    #[test]
    fn what_a_caller_needs_and_sends_is_said() {
        let doc = document(&endpoints::all());
        let op = &doc["paths"]["/v1/connections/{id}"]["put"];
        assert_eq!(op["x-roles"], json!(["editor", "admin"]));
        assert_eq!(op["parameters"][0]["name"], "id");
        assert_eq!(op["parameters"][1]["name"], "confirm");
        assert!(op["requestBody"]["content"]["application/json"]["example"].is_object());
        assert_eq!(doc["paths"]["/v1/session"]["post"]["security"], json!([]));
        let me = &doc["paths"]["/v1/me"]["get"];
        assert_ne!(me["security"], json!([]));
        assert_eq!(me["x-roles"], json!(["viewer", "editor", "admin"]));
        assert!(doc["paths"]["/v1/session"]["post"].get("x-roles").is_none());
    }
}
