-- Plenum live-test seed: shapes that introspection must report correctly —
-- MySQL dialect. Runs last, as root, with plenum_test as the default database.
--
-- This file is MySQL-specific by design. Do NOT share SQL with the
-- PostgreSQL seed (tests/live/seed/postgres/) — engine isolation is a
-- project rule.

USE plenum_test;
SET NAMES utf8mb4;

CREATE TABLE products (
    id        INT UNSIGNED   NOT NULL,
    code      VARCHAR(255)   NOT NULL,
    size      ENUM('s', 'it''s, big', 'back\\slash') NOT NULL DEFAULT 's',
    tags      SET('new', 'sale'),
    net       DECIMAL(10, 2) NOT NULL,
    gross     DECIMAL(10, 2) AS (net * 2) STORED,
    label     VARCHAR(300)   AS (CONCAT(code, '-\\x''')) VIRTUAL,
    slug      VARCHAR(20)    DEFAULT (CONCAT('a', '\\b')),
    made_at   DATETIME       NOT NULL DEFAULT CURRENT_TIMESTAMP,
    spot      POINT          NOT NULL SRID 0,
    PRIMARY KEY (id),
    -- The server reports a prefix length for a spatial index too, which has none.
    SPATIAL KEY products_spot (spot),
    UNIQUE KEY products_mixed (net, (CONCAT(slug, 'it''s')), slug),
    KEY products_prefix (id, code(10)),
    CONSTRAINT ck_products_net CHECK (net >= 0),
    CONSTRAINT ck_products_code CHECK (code <> 'it''s'),
    CONSTRAINT ck_products_off CHECK (code <> 'off') NOT ENFORCED
) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;

-- A second database, for foreign keys that leave the first one.
CREATE DATABASE plenum_other;

CREATE TABLE plenum_other.product_notes (
    id      INT          NOT NULL,
    product INT UNSIGNED NOT NULL,
    PRIMARY KEY (id),
    CONSTRAINT fk_product_notes FOREIGN KEY (product) REFERENCES plenum_test.products (id)
) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;

GRANT ALL ON plenum_other.* TO 'plenum'@'%';

-- The kind of user Plenum should be given: it can read and nothing else.
CREATE USER 'plenum_reader'@'%' IDENTIFIED BY 'plenum_pw';
GRANT SELECT ON plenum_test.* TO 'plenum_reader'@'%';
GRANT SELECT ON plenum_other.* TO 'plenum_reader'@'%';

-- A user who may read single columns, by a role. The server hides the others,
-- and their part of a key.
CREATE TABLE seats (
    room  INT NOT NULL,
    place INT NOT NULL,
    PRIMARY KEY (place, room)
) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;

CREATE TABLE bookings (
    room  INT NOT NULL,
    place INT NOT NULL,
    price INT NOT NULL,
    PRIMARY KEY (place, room),
    UNIQUE KEY bookings_price (price, room),
    CONSTRAINT ck_bookings CHECK (price > place),
    CONSTRAINT fk_bookings FOREIGN KEY (place, room) REFERENCES seats (place, room)
) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4;

CREATE TABLE refunds LIKE bookings;
ALTER TABLE refunds
    ADD CONSTRAINT fk_refunds FOREIGN KEY (place, room) REFERENCES seats (place, room);

CREATE VIEW v_bookings AS SELECT room, place FROM bookings;

CREATE ROLE 'plenum_columns';
GRANT SELECT (room) ON plenum_test.bookings TO 'plenum_columns';
GRANT SELECT (room) ON plenum_test.v_bookings TO 'plenum_columns';
GRANT SELECT (room, place, price) ON plenum_test.refunds TO 'plenum_columns';
-- A right on the whole table that does not show its columns.
GRANT DELETE ON plenum_test.bookings TO 'plenum_columns';
CREATE USER 'plenum_column_reader'@'%' IDENTIFIED BY 'plenum_pw';
GRANT 'plenum_columns' TO 'plenum_column_reader'@'%';
SET DEFAULT ROLE 'plenum_columns' TO 'plenum_column_reader'@'%';
