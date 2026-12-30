//! Checkpoint and restore: what makes a restart resume a shift rather than
//! reset it.
//!
//! Window state, rule state and publication memory live in memory because
//! Postgres cannot be in the 5,000 msg/s path. Durability is this periodic
//! snapshot: one row per model, replaced on every save.
//!
//! The publisher's four maps are saved together with the rest, each for a
//! reason of its own:
//!
//! - `seq`: without it numbering restarts at 0 and collides with rows already
//!   stored under those numbers.
//! - `last_window`: without it drop-if-older has no window memory, and a
//!   recomputed KPI for an older window would overwrite the retained message
//!   of a newer one after a restart.
//! - `last_ts`: benign alone, but it is the same memory.
//! - `last_value`: without it staleness cannot republish anything.
//!
//! The engine owns this table ([`ensure_schema`] creates it at boot); it
//! never writes `samples` or `topics`.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio_postgres::Client;

use crate::kpi::WindowAccum;
use crate::model::{KpiId, RuleId, Value};
use crate::publish::Publisher;
use crate::rule::RuleState;
use crate::window::{Watermark, WindowKey};

#[derive(Debug, Error)]
pub enum CheckpointError {
    #[error("database: {0}")]
    Database(#[from] tokio_postgres::Error),
    #[error("encoding: {0}")]
    Json(#[from] serde_json::Error),
}

/// The engine's in-memory state at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    pub watermark: Watermark,
    pub windows: HashMap<WindowKey, HashMap<KpiId, WindowAccum>>,
    pub rules: HashMap<RuleId, RuleState>,
    pub seq: HashMap<String, i64>,
    pub last_ts: HashMap<String, DateTime<Utc>>,
    pub last_window: HashMap<String, WindowKey>,
    pub last_value: HashMap<String, Value>,
    pub saved_at: DateTime<Utc>,
    /// Closed windows that took late data and have not been republished yet.
    /// Part of window state: lost, a crash between a reopen and its republish
    /// would drop a revision with nothing failing.
    pub reopened: HashSet<WindowKey>,
}

impl Checkpoint {
    /// Snapshots the engine state, taking the publisher's four maps whole.
    pub fn capture(
        watermark: Watermark,
        windows: HashMap<WindowKey, HashMap<KpiId, WindowAccum>>,
        rules: HashMap<RuleId, RuleState>,
        p: &Publisher,
        saved_at: DateTime<Utc>,
    ) -> Self {
        Checkpoint {
            watermark,
            windows,
            rules,
            seq: p.seq.clone(),
            last_ts: p.last_ts.clone(),
            last_window: p.last_window.clone(),
            last_value: p.last_value.clone(),
            saved_at,
            reopened: HashSet::new(),
        }
    }

    /// A publisher with the saved publication memory.
    /// The same checkpoint carrying the closed windows awaiting republication.
    pub fn with_reopened(mut self, reopened: HashSet<WindowKey>) -> Self {
        self.reopened = reopened;
        self
    }

    pub fn publisher(&self) -> Publisher {
        Publisher {
            seq: self.seq.clone(),
            last_ts: self.last_ts.clone(),
            last_window: self.last_window.clone(),
            last_value: self.last_value.clone(),
            last_read: HashMap::new(),
        }
    }
}

/// The stored form. `WindowKey` is a struct, which JSON cannot use as an
/// object key, so the open windows travel as a list of pairs.
#[derive(Serialize, Deserialize)]
struct Stored {
    watermark: Watermark,
    windows: Vec<(WindowKey, HashMap<KpiId, WindowAccum>)>,
    rules: HashMap<RuleId, RuleState>,
    seq: HashMap<String, i64>,
    last_ts: HashMap<String, DateTime<Utc>>,
    last_window: HashMap<String, WindowKey>,
    last_value: HashMap<String, Value>,
    #[serde(default)]
    reopened: Vec<WindowKey>,
}

/// Creates the checkpoint table if it is missing. Call once at boot: the
/// engine owns its schema, and `init.sql` only runs on an empty volume.
///
/// Under an advisory lock, because concurrent `CREATE TABLE IF NOT EXISTS`
/// can still collide on the catalog.
pub async fn ensure_schema(client: &Client) -> Result<(), CheckpointError> {
    client
        .batch_execute(
            "BEGIN;
             SELECT pg_advisory_xact_lock(7355608);
             CREATE TABLE IF NOT EXISTS engine_checkpoints (
                 model    text PRIMARY KEY,
                 saved_at timestamptz NOT NULL,
                 state    jsonb NOT NULL
             );
             COMMIT;",
        )
        .await?;
    Ok(())
}

/// Replaces the model's checkpoint. Unconditional: which save is latest is
/// decided by call order, never by comparing `saved_at`, so two saves in one
/// instant keep the second.
pub async fn save(client: &Client, model: &str, cp: &Checkpoint) -> Result<(), CheckpointError> {
    let stored = Stored {
        watermark: cp.watermark.clone(),
        windows: cp
            .windows
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        rules: cp.rules.clone(),
        seq: cp.seq.clone(),
        last_ts: cp.last_ts.clone(),
        last_window: cp.last_window.clone(),
        last_value: cp.last_value.clone(),
        reopened: cp.reopened.iter().cloned().collect(),
    };
    let state = serde_json::to_value(&stored)?;
    client
        .execute(
            "INSERT INTO engine_checkpoints (model, saved_at, state) VALUES ($1, $2, $3)
             ON CONFLICT (model) DO UPDATE SET saved_at = EXCLUDED.saved_at, state = EXCLUDED.state",
            &[&model, &cp.saved_at, &state],
        )
        .await?;
    Ok(())
}

/// The model's last checkpoint, or `None` on a first start.
pub async fn restore(client: &Client, model: &str) -> Result<Option<Checkpoint>, CheckpointError> {
    let Some(row) = client
        .query_opt(
            "SELECT saved_at, state FROM engine_checkpoints WHERE model = $1",
            &[&model],
        )
        .await?
    else {
        return Ok(None);
    };
    let saved_at: DateTime<Utc> = row.get(0);
    let state: serde_json::Value = row.get(1);
    let s: Stored = serde_json::from_value(state)?;
    Ok(Some(Checkpoint {
        watermark: s.watermark,
        windows: s.windows.into_iter().collect(),
        rules: s.rules,
        seq: s.seq,
        last_ts: s.last_ts,
        last_window: s.last_window,
        last_value: s.last_value,
        saved_at,
        reopened: s.reopened.into_iter().collect(),
    }))
}
