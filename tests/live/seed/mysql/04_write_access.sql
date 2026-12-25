-- Plenum live-test seed: users for the write-access report — MySQL dialect.
-- Runs via /docker-entrypoint-initdb.d/ after the other files, as root.
--
-- Each access_* user holds the rights its name says, so the suite can compare
-- the whole report. The password is the one every live DSN uses.
--
-- This file is MySQL-specific by design. Do NOT share SQL with the
-- PostgreSQL seed (tests/live/seed/postgres/) — engine isolation is a
-- project rule.

USE plenum_test;

CREATE USER 'access_reader'@'%' IDENTIFIED BY 'plenum_pw';
GRANT SELECT, SHOW VIEW ON plenum_test.* TO 'access_reader'@'%';

-- Writes only through roles: none of them is a default role, and one is
-- reached only through another.
CREATE ROLE 'access_writers', 'access_editors';
GRANT INSERT ON plenum_test.customers TO 'access_writers';
GRANT UPDATE (name) ON plenum_test.customers TO 'access_editors';
GRANT BINLOG_ADMIN ON *.* TO 'access_editors';
GRANT 'access_editors' TO 'access_writers';
CREATE USER 'access_member'@'%' IDENTIFIED BY 'plenum_pw';
GRANT SELECT ON plenum_test.* TO 'access_member'@'%';
GRANT 'access_writers' TO 'access_member'@'%' WITH ADMIN OPTION;

-- Whether the function writes cannot be told from the grants.
CREATE USER 'access_executor'@'%' IDENTIFIED BY 'plenum_pw';
GRANT EXECUTE ON FUNCTION plenum_test.side_effect_write TO 'access_executor'@'%';

-- Not granted to anyone: the suite makes it a mandatory role for a moment.
CREATE ROLE 'access_mandatory';
-- plenum holds FILE too, so tests that run meanwhile see no difference.
GRANT FILE ON *.* TO 'access_mandatory';
