-- Plenum live-test seed: users for the write-access report — PostgreSQL dialect.
-- Runs via /docker-entrypoint-initdb.d/ after the other files, connected to
-- plenum_test as plenum (a superuser in the official image).
--
-- Each access_* role holds the one right its name says, so the suite can
-- compare the whole report. The password is the one every live DSN uses.
--
-- This file is PostgreSQL-specific by design. Do NOT share SQL with the
-- MySQL seed (tests/live/seed/mysql/) — engine isolation is a project rule.

CREATE ROLE access_reader LOGIN PASSWORD 'plenum_pw';
GRANT SELECT ON customers, orders TO access_reader;

-- Writes only after SET ROLE, because the role inherits nothing.
CREATE ROLE access_member LOGIN NOINHERIT PASSWORD 'plenum_pw';
CREATE ROLE access_group;
GRANT INSERT ON customers TO access_group;
GRANT access_group, pg_write_server_files TO access_member;

CREATE ROLE access_column LOGIN PASSWORD 'plenum_pw';
GRANT UPDATE (name) ON customers TO access_column;

CREATE ROLE access_superuser_member LOGIN PASSWORD 'plenum_pw';
GRANT plenum TO access_superuser_member;

-- Cannot become the superuser, but owns what it owns.
CREATE ROLE access_superuser_heir LOGIN PASSWORD 'plenum_pw';
GRANT plenum TO access_superuser_heir WITH INHERIT TRUE, SET FALSE;

CREATE ROLE access_owner LOGIN PASSWORD 'plenum_pw';
CREATE SCHEMA write_access AUTHORIZATION access_owner;
CREATE TABLE write_access.owned (id integer);
ALTER TABLE write_access.owned OWNER TO access_owner;

-- Whether this function writes cannot be told from the catalogs. PUBLIC must
-- not run it, or the report on every other role would name it.
CREATE FUNCTION write_access.run_as_superuser() RETURNS integer
LANGUAGE sql SECURITY DEFINER AS 'SELECT 1';
CREATE ROLE access_definer LOGIN PASSWORD 'plenum_pw';
REVOKE EXECUTE ON FUNCTION write_access.run_as_superuser() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION write_access.run_as_superuser() TO access_definer;

CREATE ROLE access_server LOGIN CREATEDB CREATEROLE REPLICATION PASSWORD 'plenum_pw';
GRANT pg_monitor TO access_server;
GRANT access_group TO access_server WITH ADMIN OPTION;
GRANT ALTER SYSTEM ON PARAMETER log_statement TO access_server;
GRANT CREATE ON SCHEMA public TO access_server;
GRANT CREATE ON DATABASE plenum_test TO access_server;
GRANT USAGE ON SEQUENCE type_matrix_id_seq TO access_server;
GRANT UPDATE ON LARGE OBJECT 4242 TO access_server;
GRANT SELECT ON orders TO access_server WITH GRANT OPTION;

-- A hardened database: one of the catalogs is closed, so the report has to
-- say that it does not know. Catalog privileges belong to one database.
CREATE DATABASE access_closed;
\connect access_closed
REVOKE SELECT ON pg_catalog.pg_foreign_server FROM PUBLIC;
