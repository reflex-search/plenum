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

-- Profiles that would end queries early and call the partial result a success. Every overflow mode
-- of the server is here, which a live test checks.
CREATE SETTINGS PROFILE plenum_partial SETTINGS
    distinct_overflow_mode = 'break',
    group_by_overflow_mode = 'break',
    join_overflow_mode = 'break',
    read_overflow_mode = 'break',
    read_overflow_mode_leaf = 'break',
    result_overflow_mode = 'break',
    set_overflow_mode = 'break',
    sort_overflow_mode = 'break',
    timeout_overflow_mode = 'break',
    timeout_overflow_mode_leaf = 'break',
    transfer_overflow_mode = 'break',
    skip_unavailable_shards = 1,
    max_rows_in_distinct = 2;
CREATE SETTINGS PROFILE plenum_partial_fixed SETTINGS
    distinct_overflow_mode = 'break', max_rows_in_distinct = 2, readonly = 1;
CREATE SETTINGS PROFILE plenum_first_rows SETTINGS limit = 1, offset = 1;
CREATE SETTINGS PROFILE plenum_limit_fixed SETTINGS limit = 5, readonly = 1;
CREATE SETTINGS PROFILE plenum_offset_fixed SETTINGS offset = 1, readonly = 1;
CREATE SETTINGS PROFILE plenum_cached SETTINGS use_query_cache = 1;
CREATE USER plenum_limit_fixed IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_limit_fixed;
CREATE USER plenum_offset_fixed IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_offset_fixed;
CREATE USER plenum_cached IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_cached;
CREATE USER plenum_partial IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_partial;
CREATE USER plenum_partial_fixed IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_partial_fixed;
CREATE USER plenum_first_rows IDENTIFIED BY 'plenum_pw' SETTINGS PROFILE plenum_first_rows;

-- A user that sees only some columns.
CREATE USER plenum_columns IDENTIFIED BY 'plenum_pw';
GRANT SELECT(id, name) ON plenum_test.customers TO plenum_columns;
GRANT SELECT(customer_id) ON plenum_test.v_order_totals TO plenum_columns;
GRANT SELECT ON plenum_test.orders TO plenum_columns;
GRANT SELECT ON plenum_test.* TO plenum_partial, plenum_partial_fixed, plenum_first_rows;
