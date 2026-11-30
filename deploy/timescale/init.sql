-- Historian schema. Runs once, on first start of an empty data volume.

CREATE EXTENSION IF NOT EXISTS timescaledb;

-- One row per MQTT topic. Samples reference it so the wide topic string is
-- stored once rather than on every row.
CREATE TABLE topics (
    id    SERIAL PRIMARY KEY,
    topic TEXT UNIQUE NOT NULL,
    kind  TEXT NOT NULL CHECK (kind IN ('raw', 'uns', 'meta'))
);

-- Quality codes: good 0, stale 1, bad 2.
--
-- num and num_i64 are a pair, not alternatives. num is an approximate double
-- populated for every numeric sample, so charting and aggregation work for all
-- tags without knowing the declared type. num_i64 is the exact value for
-- integral types, which a double cannot hold above 2^53 -- an Int64 counter at
-- 9007199254740993 would read back as 9007199254740992. A UInt64 above 2^63-1
-- does not fit num_i64 either and is stored as an exact decimal string in txt.
-- See docs/decisions/0001-large-integer-tag-values.md.
CREATE TABLE samples (
    time        TIMESTAMPTZ NOT NULL,
    topic_id    INT NOT NULL REFERENCES topics (id),
    num         DOUBLE PRECISION,
    num_i64     BIGINT,
    txt         TEXT,
    quality     SMALLINT NOT NULL,
    seq         BIGINT NOT NULL DEFAULT -1,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

SELECT create_hypertable('samples', 'time', chunk_time_interval => INTERVAL '1 day');

-- The dedup key is source + source timestamp + sequence number. The topic
-- identifies the source, and the index carries the partitioning column, which
-- a unique index on a hypertable must. Re-delivered messages collide here and
-- the historian inserts with ON CONFLICT DO NOTHING.
CREATE UNIQUE INDEX samples_dedup ON samples (topic_id, time, seq);

ALTER TABLE samples SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'topic_id',
    timescaledb.compress_orderby = 'time DESC'
);

SELECT add_compression_policy('samples', INTERVAL '7 days');
SELECT add_retention_policy('samples', INTERVAL '90 days');
