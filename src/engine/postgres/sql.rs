//! Every SQL text this engine writes itself.

use std::time::Duration;

pub(super) const SET_SESSION_READ_ONLY: &str = "SET default_transaction_read_only = ON";

pub(super) const SERVER_INFO: &str = "SELECT version(), current_database(), current_user";

pub(super) const CURRENT_SCHEMA: &str = "SELECT current_schema()";

pub(super) const DATABASES: &str = "
    SELECT datname
    FROM pg_catalog.pg_database
    WHERE datistemplate = false
    ORDER BY datname";

pub(super) const SCHEMAS: &str = "
    SELECT schema_name
    FROM information_schema.schemata
    WHERE schema_name NOT IN ('pg_catalog', 'information_schema', 'pg_toast', 'pg_temp_1', 'pg_toast_temp_1')
    ORDER BY schema_name";

/// `$1` schema.
pub(super) const TABLES: &str = "
    SELECT table_name
    FROM information_schema.tables
    WHERE table_schema = $1
    AND table_type = 'BASE TABLE'
    ORDER BY table_name";

/// `$1` schema.
pub(super) const VIEWS: &str = "
    SELECT table_name
    FROM information_schema.views
    WHERE table_schema = $1
    ORDER BY table_name";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const INDEXES: &str = "
    SELECT indexname, tablename, indexdef
    FROM pg_indexes
    WHERE schemaname = $1 AND ($2::text IS NULL OR tablename = $2::text)
    ORDER BY indexname";

/// `$1` schema, `$2` table.
pub(super) const TABLE_EXISTS: &str = "
    SELECT COUNT(*) > 0
    FROM information_schema.tables
    WHERE table_schema = $1 AND table_name = $2 AND table_type = 'BASE TABLE'";

/// `$1` schema, `$2` view. The definition is `NULL` without privileges on the view.
pub(super) const VIEW_DEFINITION: &str = "
    SELECT view_definition
    FROM information_schema.views
    WHERE table_schema = $1 AND table_name = $2";

/// `$1` schema, `$2` table or view.
pub(super) const COLUMNS: &str = "
    SELECT c.column_name, c.data_type, c.is_nullable, c.column_default,
           pgd.description
    FROM information_schema.columns c
    LEFT JOIN pg_catalog.pg_statio_all_tables st
        ON st.schemaname = c.table_schema AND st.relname = c.table_name
    LEFT JOIN pg_catalog.pg_description pgd
        ON pgd.objoid = st.relid AND pgd.objsubid = c.ordinal_position
    WHERE c.table_schema = $1 AND c.table_name = $2
    ORDER BY c.ordinal_position";

/// `$1` schema, `$2` table. The row count is -1 on a table that was never analyzed.
pub(super) const TABLE_META: &str = "
    SELECT obj_description(c.oid, 'pg_class'), c.reltuples::bigint
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND c.relname = $2";

/// `$1` schema, `$2` table.
pub(super) const PRIMARY_KEY: &str = "
    SELECT kcu.column_name
    FROM information_schema.table_constraints tc
    JOIN information_schema.key_column_usage kcu
      ON tc.constraint_name = kcu.constraint_name
      AND tc.table_schema = kcu.table_schema
    WHERE tc.constraint_type = 'PRIMARY KEY'
      AND tc.table_schema = $1
      AND tc.table_name = $2
    ORDER BY kcu.ordinal_position";

/// `$1` schema, `$2` table. `position_in_unique_constraint` pairs the columns of a composite key.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT
        tc.constraint_name,
        kcu.column_name,
        ccu.table_name AS foreign_table_name,
        ccu.column_name AS foreign_column_name
    FROM information_schema.table_constraints AS tc
    JOIN information_schema.key_column_usage AS kcu
      ON kcu.constraint_name = tc.constraint_name
      AND kcu.table_schema = tc.table_schema
    JOIN information_schema.referential_constraints AS rc
      ON rc.constraint_name = tc.constraint_name
      AND rc.constraint_schema = tc.table_schema
    JOIN information_schema.key_column_usage AS ccu
      ON ccu.constraint_name = rc.unique_constraint_name
      AND ccu.constraint_schema = rc.unique_constraint_schema
      AND ccu.ordinal_position = kcu.position_in_unique_constraint
    WHERE tc.constraint_type = 'FOREIGN KEY'
      AND tc.table_schema = $1
      AND tc.table_name = $2
    ORDER BY tc.constraint_name, kcu.ordinal_position";

pub(super) fn set_statement_timeout(limit: Duration) -> String {
    format!("SET statement_timeout = '{}ms'", limit.as_millis())
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN (FORMAT JSON) {statement}")
}

/// The server's version as a number, such as 160004.
pub(super) const SERVER_VERSION_NUMBER: &str = "SELECT current_setting('server_version_num')::int4";

/// Every right to write that the login role can use, itself or through `SET ROLE`. The first
/// column is 0 for a right beyond single objects, 1 for one object, 2 for a function that may or
/// may not write. `reads` names the rights that only read. Large objects are not told apart.
/// Rights every role has are left out: temporary tables, new large objects, `pg_settings`.
pub(super) fn write_rights(server_version: i32) -> String {
    let settable = if server_version >= 160_000 { "SET" } else { "MEMBER" };
    let parameters = if server_version >= 150_000 {
        "UNION ALL SELECT paracl, 10, '{}', 'parameter ' || parname
         FROM pg_catalog.pg_parameter_acl"
    } else {
        ""
    };
    format!(
        "
    WITH acting AS (
        SELECT r.oid, r.rolsuper, r.rolcreatedb, r.rolcreaterole, r.rolreplication,
               CASE WHEN r.oid = me.oid THEN ''
                    ELSE ' through role ' || quote_ident(r.rolname) END AS via
        FROM pg_catalog.pg_roles me
        JOIN pg_catalog.pg_roles r
          ON r.oid = me.oid OR (NOT me.rolsuper AND pg_has_role(me.oid, r.oid, '{settable}'))
        WHERE me.rolname = session_user
    ), held AS (
        SELECT DISTINCT r.oid, r.rolname
        FROM (SELECT oid, rolname FROM pg_catalog.pg_roles UNION ALL SELECT 0, NULL) r
        JOIN acting a ON r.oid = 0 OR pg_has_role(a.oid, r.oid, 'USAGE')
        WHERE NOT EXISTS (SELECT FROM acting WHERE rolsuper)
    ), granted (acl, owner, reads, object) AS (
        SELECT c.relacl, c.relowner, '{{SELECT}}'::text[],
               quote_ident(n.nspname) || '.' || quote_ident(c.relname)
        FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE c.oid <> 'pg_catalog.pg_settings'::regclass
        UNION ALL
        SELECT a.attacl, c.relowner, '{{SELECT}}',
               quote_ident(n.nspname) || '.' || quote_ident(c.relname)
               || '(' || quote_ident(a.attname) || ')'
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        UNION ALL
        SELECT nspacl, nspowner, '{{USAGE}}', 'schema ' || quote_ident(nspname)
        FROM pg_catalog.pg_namespace
        UNION ALL
        SELECT datacl, datdba, '{{CONNECT,TEMPORARY}}', 'database ' || quote_ident(datname)
        FROM pg_catalog.pg_database
        UNION ALL
        SELECT srvacl, srvowner, '{{}}', 'foreign server ' || quote_ident(srvname)
        FROM pg_catalog.pg_foreign_server
        UNION ALL
        SELECT fdwacl, fdwowner, '{{}}', 'foreign data wrapper ' || quote_ident(fdwname)
        FROM pg_catalog.pg_foreign_data_wrapper
        UNION ALL
        SELECT lomacl, lomowner, '{{SELECT}}', 'large objects'
        FROM pg_catalog.pg_largeobject_metadata
        {parameters}
    )
    SELECT 0, attribute || via
    FROM acting,
        LATERAL (VALUES (rolsuper, 'superuser'),
                        (rolcreatedb AND NOT rolsuper, 'CREATEDB'),
                        (rolcreaterole AND NOT rolsuper, 'CREATEROLE'),
                        (rolreplication AND NOT rolsuper, 'REPLICATION')) v (is_set, attribute)
    WHERE is_set
    UNION
    SELECT 0, 'member of ' || rolname
    FROM held
    WHERE oid < 16384 AND rolname LIKE 'pg\\_%' AND rolname NOT IN (
        'pg_database_owner', 'pg_monitor', 'pg_read_all_data', 'pg_read_all_settings',
        'pg_read_all_stats', 'pg_read_server_files', 'pg_stat_scan_tables',
        'pg_use_reserved_connections')
    UNION
    SELECT 0, 'ADMIN OPTION on role ' || quote_ident(r.rolname)
    FROM pg_catalog.pg_auth_members m
    JOIN held h ON h.oid = m.member
    JOIN pg_catalog.pg_roles r ON r.oid = m.roleid
    WHERE m.admin_option
    UNION
    SELECT 1, 'owner of ' || coalesce(o.type || ' ' || o.identity, 'large objects')
    FROM pg_catalog.pg_shdepend d
    JOIN held h ON h.oid = d.refobjid
    LEFT JOIN LATERAL pg_identify_object(d.classid, d.objid, d.objsubid) o
      ON d.classid <> 'pg_catalog.pg_largeobject'::regclass
    WHERE d.refclassid = 'pg_catalog.pg_authid'::regclass AND d.deptype = 'o'
      AND (d.dbid = 0 OR d.dbid = (
          SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database()))
      AND d.classid NOT IN ('pg_catalog.pg_default_acl'::regclass,
                            'pg_catalog.pg_user_mapping'::regclass)
      AND coalesce(o.schema, '') NOT LIKE 'pg\\_temp%'
    UNION
    SELECT 1, CASE WHEN x.privilege_type = ANY (g.reads) THEN 'GRANT OPTION for ' ELSE '' END
              || x.privilege_type || ' on ' || g.object
    FROM granted g
    CROSS JOIN LATERAL aclexplode(g.acl) x
    JOIN held h ON h.oid = x.grantee
    WHERE g.owner NOT IN (SELECT oid FROM held)
      AND (x.privilege_type <> ALL (g.reads) OR x.is_grantable)
    UNION
    SELECT 1, 'lo_compat_privileges opens all large objects'
    WHERE current_setting('lo_compat_privileges')::bool AND EXISTS (SELECT FROM held)
    UNION
    SELECT 2, 'EXECUTE on ' || CASE WHEN p.prosecdef THEN 'SECURITY DEFINER ' ELSE '' END
              || o.type || ' ' || o.identity
    FROM pg_catalog.pg_proc p
    CROSS JOIN LATERAL pg_identify_object('pg_catalog.pg_proc'::regclass, p.oid, 0) o
    WHERE EXISTS (SELECT FROM held)
      AND p.proowner NOT IN (SELECT oid FROM held)
      AND p.prorettype NOT IN ('trigger'::regtype, 'event_trigger'::regtype)
      AND (p.prosecdef OR (p.pronamespace = 'pg_catalog'::regnamespace AND EXISTS (
          SELECT FROM aclexplode(p.proacl) x
          JOIN held h ON h.oid = x.grantee
          WHERE x.grantee >= 16384)))
      AND EXISTS (
          SELECT FROM acting a
          WHERE has_function_privilege(a.oid, p.oid, 'EXECUTE')
            AND has_schema_privilege(a.oid, p.pronamespace, 'USAGE'))"
    )
}
