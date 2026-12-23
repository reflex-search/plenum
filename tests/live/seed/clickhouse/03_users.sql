-- Users whose own profile already sets the server's `readonly` mode.
CREATE SETTINGS PROFILE plenum_readonly_1 SETTINGS readonly = 1;
CREATE SETTINGS PROFILE plenum_readonly_2 SETTINGS readonly = 2;
CREATE USER plenum_ro1 IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_readonly_1;
CREATE USER plenum_ro2 IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_readonly_2;
GRANT SELECT ON plenum_test.* TO plenum_ro1, plenum_ro2;

-- A user that may write only through a role of a role, which is not active by itself.
CREATE ROLE plenum_writer;
GRANT INSERT ON plenum_test.orders TO plenum_writer;
CREATE ROLE plenum_staff;
GRANT plenum_writer TO plenum_staff;
CREATE USER plenum_by_role IDENTIFIED BY 'plenum_pw' DEFAULT ROLE NONE;
GRANT plenum_staff TO plenum_by_role;
GRANT SELECT ON plenum_test.* TO plenum_by_role;
