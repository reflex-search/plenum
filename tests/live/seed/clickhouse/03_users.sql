-- Users whose own profile already sets the server's `readonly` mode.
CREATE SETTINGS PROFILE plenum_readonly_1 SETTINGS readonly = 1;
CREATE SETTINGS PROFILE plenum_readonly_2 SETTINGS readonly = 2;
CREATE USER plenum_ro1 IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_readonly_1;
CREATE USER plenum_ro2 IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_readonly_2;
GRANT SELECT ON plenum_test.* TO plenum_ro1, plenum_ro2;
