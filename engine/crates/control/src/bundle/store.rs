//! Reading what a bundle is about, and writing what a [`super::Plan`] says.
//! Both are part of whatever transaction the caller has open.

use std::collections::{BTreeMap, BTreeSet};

use ::alarms::rule::{CodeTable, Rule};
use modelling::schema::{self, Audit};
use serde::de::DeserializeOwned;
use tokio_postgres::Client;

use super::{Here, Plan, Write};
use crate::alarms::store as alarms;
use crate::connections::{store as connections, DEFAULT_RUNTIME};
use crate::integrations::store as integrations;

async fn rows<T: DeserializeOwned>(db: &Client, table: &str) -> Result<Vec<T>, String> {
    let rows = db
        .query(
            &format!("SELECT to_jsonb(t) FROM {table} t ORDER BY id"),
            &[],
        )
        .await
        .map_err(words)?;
    rows.iter()
        .map(|r| serde_json::from_value(r.get(0)).map_err(|e| format!("{table}: {e}")))
        .collect()
}

fn words(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub async fn here(db: &Client) -> Result<Here, String> {
    let mut runtimes: BTreeSet<String> = connections::runtimes(db)
        .await
        .map_err(words)?
        .into_iter()
        .map(|r| r.id)
        .collect();
    runtimes.insert(DEFAULT_RUNTIME.to_string());
    let stored = schema::read_revisions(db).await.map_err(words)?;
    let (_, destinations, routes) = integrations::everything(db).await.map_err(words)?;
    Ok(Here {
        runtimes,
        connections: connections::list(db).await.map_err(words)?,
        revisions: stored.iter().map(|(m, _)| m.revision.clone()).collect(),
        lines: stored
            .into_iter()
            .map(|(m, state)| (m, state == "active"))
            .collect(),
        destinations,
        routes,
        code_tables: rows::<CodeTable>(db, "code_tables").await?,
        rules: rows::<Rule>(db, "alarm_rules").await?,
    })
}

fn changed() -> String {
    "something was changed while this was being imported; check the file again".to_string()
}

/// Writes all of `plan`. A failure leaves it to the caller to roll back.
pub async fn write(db: &Client, plan: &Plan, here: &Here, by: &str) -> Result<(), String> {
    let mut tables: BTreeMap<String, i64> = here
        .code_tables
        .iter()
        .map(|t| (t.name.clone(), t.id))
        .collect();
    let mut devices: BTreeMap<String, i64> = BTreeMap::new();
    for c in &here.connections {
        devices.entry(c.name.clone()).or_insert(c.id);
    }
    let mut destinations: BTreeMap<String, i64> = here
        .destinations
        .iter()
        .map(|d| (d.name.clone(), d.id))
        .collect();
    let audit = Audit {
        actor: by,
        document: None,
    };
    for w in &plan.writes {
        match w {
            Write::CodeTable(t) => {
                let saved = alarms::save_code_table(db, t, by)
                    .await
                    .map_err(words)?
                    .ok_or_else(changed)?;
                if let Some(id) = saved["id"].as_i64() {
                    tables.insert(t.name.clone(), id);
                }
            }
            Write::Connection(c) => {
                let id = if c.id == 0 {
                    connections::create(db, c, by).await.map_err(words)?.id
                } else {
                    connections::update(db, c, by)
                        .await
                        .map_err(words)?
                        .ok_or_else(changed)?
                        .id
                };
                devices.insert(c.name.clone(), id);
            }
            Write::Line(model) => {
                schema::store_draft_within(db, model, Some(&audit))
                    .await
                    .map_err(words)?;
            }
            Write::Destination(d) => {
                let saved = if d.id == 0 {
                    integrations::create_destination(db, d, by)
                        .await
                        .map_err(words)?
                } else {
                    integrations::update_destination(db, d, by)
                        .await
                        .map_err(words)?
                        .ok_or_else(changed)?
                };
                destinations.insert(saved.name, saved.id);
            }
            Write::Route(r, to) => {
                let mut r = r.clone();
                r.destination_id = *destinations.get(to).ok_or_else(changed)?;
                if r.id == 0 {
                    integrations::create_route(db, &r, by)
                        .await
                        .map_err(words)?;
                } else {
                    integrations::update_route(db, &r, by)
                        .await
                        .map_err(words)?
                        .ok_or_else(changed)?;
                }
            }
            Write::AlarmRule {
                rule,
                device,
                code_table,
            } => {
                let mut rule = rule.clone();
                if let Some(name) = device {
                    rule.connection_id = Some(*devices.get(name).ok_or_else(changed)?);
                }
                if let Some(name) = code_table {
                    rule.code_table_id = Some(*tables.get(name).ok_or_else(changed)?);
                }
                alarms::save_rule(db, &rule, by)
                    .await
                    .map_err(words)?
                    .ok_or_else(changed)?;
            }
        }
    }
    Ok(())
}
