//! What this version adds to the storage schema.
//!
//! `deploy/timescale/init.sql` runs once, on an empty database, so an install
//! that already has history gets anything newer from here, at every start.
//! Each step does nothing when it is already done.

use tokio_postgres::{Client, Error};

/// How far back the hourly summaries follow late readings.
///
/// This has to stay under the shortest time readings may be kept. Refreshing a
/// summary over readings that have been deleted empties it, and the summaries
/// are what is left of those hours. So it is a fixed length, and does not grow
/// with the setting: raised from 90 days to a year, it would reach back over
/// the nine months that are already gone.
pub const SUMMARIES_FOLLOW_DAYS: i32 = 6;

/// The view, before anything is in it.
pub const SUMMARIES: &str = "
    CREATE MATERIALIZED VIEW IF NOT EXISTS samples_hourly
      WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
    SELECT topic_id,
           time_bucket(INTERVAL '1 hour', time) AS hour,
           unit,
           count(*)         AS readings,
           min(num)         AS min,
           max(num)         AS max,
           avg(num)         AS average,
           first(num, time) AS first,
           last(num, time)  AS last
      FROM samples
     WHERE num IS NOT NULL AND quality = 0
     GROUP BY 1, 2, 3
      WITH NO DATA";

/// Adds the column a reading's unit is stored in.
///
/// Looks before it alters, because even an `ALTER TABLE` with nothing to do
/// waits for everybody who is reading the table.
pub async fn ensure_units(client: &Client) -> Result<(), Error> {
    let there: bool = client
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_attribute
              WHERE attrelid = 'samples'::regclass AND attname = 'unit' AND NOT attisdropped)",
            &[],
        )
        .await?
        .get(0);
    if !there {
        client
            .batch_execute("ALTER TABLE samples ADD COLUMN IF NOT EXISTS unit TEXT")
            .await?;
    }
    Ok(())
}

/// Keeps an hourly summary of every numeric tag, which outlives the readings.
///
/// Good readings only, and each counts once: `average` is the mean of the
/// readings and not of the time between them, so a tag that reports only when
/// it changes is weighted towards the moments it changed. A tag whose unit
/// changed within an hour has a row for each unit.
///
/// The first run summarises everything stored, which on a long history takes a
/// while, so this belongs on a connection of its own. The refresh job is added
/// last: a run that was cut short finds none and starts again.
pub async fn ensure_summaries(client: &Client) -> Result<(), Error> {
    client.batch_execute(SUMMARIES).await?;
    let kept_up: bool = client
        .query_one(
            "SELECT EXISTS (
                 SELECT 1 FROM timescaledb_information.jobs j
                   JOIN timescaledb_information.continuous_aggregates a
                     ON (a.materialization_hypertable_schema, a.materialization_hypertable_name)
                      = (j.hypertable_schema, j.hypertable_name)
                  WHERE a.view_name = 'samples_hourly'
                    AND j.proc_name = 'policy_refresh_continuous_aggregate')",
            &[],
        )
        .await?
        .get(0);
    if kept_up {
        return Ok(());
    }
    client
        .batch_execute(
            "CALL refresh_continuous_aggregate('samples_hourly', NULL, now() - INTERVAL '1 hour')",
        )
        .await?;
    client
        .batch_execute(&format!(
            "SELECT add_continuous_aggregate_policy('samples_hourly',
                 start_offset => INTERVAL '{SUMMARIES_FOLLOW_DAYS} days',
                 end_offset => INTERVAL '1 hour',
                 schedule_interval => INTERVAL '30 minutes',
                 if_not_exists => true)"
        ))
        .await
}
