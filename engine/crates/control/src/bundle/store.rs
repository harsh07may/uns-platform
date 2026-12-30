//! Reading what a bundle is about, and writing what a [`super::Plan`] says.
//! Both are part of whatever transaction the caller has open.

use std::collections::{BTreeMap, BTreeSet};

use ::alarms::rule::{CodeTable, Rule};
use modelling::schema::{self, Audit};
use serde::de::DeserializeOwned;
use tokio_postgres::Client;

use super::{Here, Names, Plan, Write};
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
    // What the plan calls a thing to the id it has.
    fn ids<T>(names: Vec<String>, things: &[T], id: fn(&T) -> i64) -> BTreeMap<String, i64> {
        names.into_iter().zip(things.iter().map(id)).collect()
    }
    let names = Names::of(here);
    let mut tables = ids(names.code_tables, &here.code_tables, |t| t.id);
    let mut devices = ids(names.devices, &here.connections, |c| c.id);
    let mut destinations = ids(names.destinations, &here.destinations, |d| d.id);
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
                if let (0, Some(id)) = (t.id, saved["id"].as_i64()) {
                    tables.insert(t.name.clone(), id);
                }
            }
            Write::Connection(c) => {
                if c.id == 0 {
                    let saved = connections::create(db, c, by).await.map_err(words)?;
                    devices.insert(saved.name, saved.id);
                } else {
                    connections::update(db, c, by)
                        .await
                        .map_err(words)?
                        .ok_or_else(changed)?;
                }
            }
            Write::Line(model) => {
                schema::store_draft_within(db, model, Some(&audit))
                    .await
                    .map_err(words)?;
            }
            Write::Destination(d) => {
                if d.id == 0 {
                    let saved = integrations::create_destination(db, d, by)
                        .await
                        .map_err(words)?;
                    destinations.insert(saved.name, saved.id);
                } else {
                    integrations::update_destination(db, d, by)
                        .await
                        .map_err(words)?
                        .ok_or_else(changed)?;
                }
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
