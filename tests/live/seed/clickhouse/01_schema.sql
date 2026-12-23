-- Plenum live-test seed schema, ClickHouse dialect.
-- Runs via /docker-entrypoint-initdb.d/ on a fresh container; the database
-- plenum_test is created by the entrypoint from CLICKHOUSE_DB.
--
-- Do NOT share SQL with the other engines' seeds: engine isolation is a
-- project rule.

USE plenum_test;

CREATE TABLE type_matrix (
    id            UInt32,
    c_uint8       UInt8,
    c_int64       Int64,
    c_uint64      UInt64,
    c_int128      Int128,
    c_uint256     UInt256,
    c_decimal     Decimal(12, 4),
    c_decimal76   Decimal(76, 20),
    c_float32     Float32,
    c_float64     Float64,
    c_bool        Bool,
    c_string      String,
    c_fixed       FixedString(3),
    c_date        Date,
    c_date32      Date32,
    c_datetime    DateTime('UTC'),
    c_datetime64  DateTime64(6, 'UTC'),
    c_uuid        UUID,
    c_enum        Enum8('red' = 1, 'green' = 2),
    c_ipv4        IPv4,
    c_ipv6        IPv6,
    c_array       Array(Nullable(UInt64)),
    c_map         Map(String, Decimal(9, 2)),
    c_tuple       Tuple(UInt8, String),
    c_named       Tuple(price Decimal(9, 2), label String),
    c_nested      Nested(sku String, qty UInt8),
    c_low         LowCardinality(Nullable(String)),
    c_nullable    Nullable(Int32)
) ENGINE = MergeTree ORDER BY id;

CREATE TABLE customers (
    id       UInt32,
    name     String DEFAULT 'anonymous',
    email    Nullable(String) COMMENT 'where invoices go',
    name_len UInt64 MATERIALIZED length(name),
    initial  String ALIAS substring(name, 1, 1),
    raw_name String EPHEMERAL 'x',
    INDEX idx_customers_email email TYPE bloom_filter GRANULARITY 1,
    CONSTRAINT customers_have_a_name CHECK name != '' AND id > 0,
    CONSTRAINT names_are_short ASSUME name_len < 100
) ENGINE = MergeTree ORDER BY id
COMMENT 'people who buy';

CREATE TABLE orders (
    customer_id UInt32,
    order_no    UInt32,
    placed_at   DateTime('UTC'),
    total       Decimal(10, 2),
    INDEX idx_orders_total total TYPE minmax GRANULARITY 4
) ENGINE = MergeTree
PRIMARY KEY (customer_id, toDate(placed_at))
ORDER BY (customer_id, toDate(placed_at), order_no);

CREATE VIEW v_order_totals AS
SELECT customer_id, sum(total) AS total FROM orders GROUP BY customer_id;

CREATE MATERIALIZED VIEW mv_order_counts
ENGINE = SummingMergeTree ORDER BY customer_id
AS SELECT customer_id, count() AS orders FROM orders GROUP BY customer_id;

-- The live read-only suite checks that this table never changes.
CREATE TABLE side_effect_canary (note String) ENGINE = MergeTree ORDER BY note;
