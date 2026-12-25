-- Plenum live-test seed: shapes that introspection must report correctly —
-- PostgreSQL dialect. Runs last, connected to plenum_test as plenum.
--
-- This file is PostgreSQL-specific by design. Do NOT share SQL with the
-- MySQL seed (tests/live/seed/mysql/) — engine isolation is a project rule.

CREATE DOMAIN mood_domain AS mood;

CREATE TABLE products (
    id         integer        NOT NULL,
    tenant     integer        NOT NULL,
    code       varchar(255)   NOT NULL,
    mood       mood           NOT NULL DEFAULT 'ok',
    moods      mood[],
    felt       mood_domain,
    net        numeric(10, 2) NOT NULL,
    gross      numeric(10, 2) GENERATED ALWAYS AS (net * 2) STORED,
    deleted_at timestamp,
    "a, (b)"   integer,
    -- Not the default name, which ends in _pkey.
    CONSTRAINT products_key PRIMARY KEY (tenant, id),
    CONSTRAINT ck_shared CHECK (net >= 0)
);

-- Text such as "((a, b))" or "INCLUDE (x)" must not be mistaken for columns.
CREATE UNIQUE INDEX products_active_code ON products (code DESC) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX products_covering ON products (tenant, code) INCLUDE (net, mood);
CREATE INDEX products_expression ON products (lower(code), COALESCE(net, 0::numeric), "a, (b)");
-- A name that ends like a primary key does not make one.
CREATE INDEX products_code_pkey ON products (code);

-- PostgreSQL allows one constraint name on many tables of a schema. Both
-- foreign keys here are called fk_shared and refer to different tables.
CREATE TABLE reviews (
    id       integer NOT NULL PRIMARY KEY,
    tenant   integer NOT NULL,
    product  integer NOT NULL,
    stars    integer NOT NULL,
    CONSTRAINT ck_shared CHECK (stars BETWEEN 1 AND 5),
    CONSTRAINT fk_shared FOREIGN KEY (tenant, product) REFERENCES products (tenant, id)
);

CREATE TABLE visits (
    id   integer NOT NULL PRIMARY KEY,
    page integer NOT NULL,
    CONSTRAINT fk_shared FOREIGN KEY (page) REFERENCES analytics.page_views (id)
);

CREATE MATERIALIZED VIEW mv_product_codes AS
SELECT tenant, code, mood FROM products;

CREATE UNIQUE INDEX mv_product_codes_key ON mv_product_codes (tenant, code);

COMMENT ON COLUMN mv_product_codes.code IS 'as printed';

-- A partitioned table, its partition, and a foreign key to it. PostgreSQL
-- stores one more constraint row per partition for such a key.
CREATE TABLE readings (
    day   date    NOT NULL PRIMARY KEY,
    value integer NOT NULL
) PARTITION BY RANGE (day);

CREATE TABLE readings_2024 PARTITION OF readings
    FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');

CREATE TABLE reading_notes (
    day  date NOT NULL CONSTRAINT fk_reading REFERENCES readings (day),
    note text NOT NULL
);

-- Never queried, so the wrapper needs no handler.
CREATE FOREIGN DATA WRAPPER plenum_nowhere;
CREATE SERVER plenum_nowhere FOREIGN DATA WRAPPER plenum_nowhere;
CREATE FOREIGN TABLE remote_prices (sku text NOT NULL, price numeric(8, 2)) SERVER plenum_nowhere;

-- A type can take NOT NULL from a domain below it. A view keeps the type but
-- not the promise: the outer join gives NULL.
CREATE DOMAIN filled AS text NOT NULL;
CREATE DOMAIN filled_short AS filled CHECK (length(VALUE) < 10);
CREATE DOMAIN filled_code AS filled_short;
CREATE TABLE seats (
    room  integer NOT NULL,
    place integer NOT NULL,
    label filled_code,
    PRIMARY KEY (place, room)
);
CREATE VIEW v_seat_labels AS
SELECT seats.label FROM products LEFT JOIN seats ON seats.room = products.id;

CREATE TABLE bookings (
    room  integer NOT NULL,
    place integer NOT NULL,
    price integer NOT NULL,
    PRIMARY KEY (place, room),
    CONSTRAINT ck_bookings CHECK (price > place),
    CONSTRAINT fk_bookings FOREIGN KEY (place, room) REFERENCES seats (place, room)
);
INSERT INTO seats VALUES (1, 1, 'a'), (2, 1, 'b');
INSERT INTO bookings VALUES (1, 1, 5), (2, 1, 5);
-- Fails because of the equal prices, and leaves an index that guarantees nothing.
\set ON_ERROR_STOP off
CREATE UNIQUE INDEX CONCURRENTLY bookings_price ON bookings (price);
\set ON_ERROR_STOP on

-- A role that may read single columns.
CREATE ROLE plenum_column_reader LOGIN PASSWORD 'plenum_pw';
GRANT USAGE ON SCHEMA public TO plenum_column_reader;
GRANT SELECT (room) ON bookings TO plenum_column_reader;

-- The kind of role Plenum should be given: it can read and nothing else.
CREATE ROLE plenum_reader LOGIN PASSWORD 'plenum_pw';
GRANT USAGE ON SCHEMA public, analytics TO plenum_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA public, analytics TO plenum_reader;
