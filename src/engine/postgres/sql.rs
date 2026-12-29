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

/// `$1` schema, `$2` table or `NULL` for every table. Partitions and foreign tables are tables.
/// The row count is -1 on a table that was never analyzed.
pub(super) const TABLES: &str = "
    SELECT c.relname, pg_catalog.obj_description(c.oid, 'pg_class'), c.reltuples::bigint
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('r', 'p', 'f')
      AND (pg_catalog.pg_has_role(c.relowner, 'USAGE')
           OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
           OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))
    ORDER BY c.relname";

/// `$1` schema, `$2` view or `NULL` for every view, `$3` whether to read the definitions,
/// which waits for a lock on each view.
pub(super) const VIEWS: &str = "
    SELECT c.relname, c.relkind = 'm', CASE WHEN $3 THEN pg_catalog.pg_get_viewdef(c.oid) END
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('v', 'm')
      AND (pg_catalog.pg_has_role(c.relowner, 'USAGE')
           OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
           OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))
    ORDER BY c.relname";

/// `$1` schema, `$2` table or view, or `NULL` for all. An enum is also found as the element of an
/// array and as the base of a domain. A domain is `NOT NULL` when any domain below it is, but a
/// view can give `NULL` all the same.
pub(super) const COLUMNS: &str = "
    WITH RECURSIVE enum_types (type, enum) AS (
        SELECT oid, oid FROM pg_catalog.pg_type WHERE typtype = 'e'
        UNION ALL
        SELECT t.oid, e.enum
        FROM enum_types e
        JOIN pg_catalog.pg_type t
          ON e.type = CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.typelem END
    ), not_null_domains (type) AS (
        SELECT oid FROM pg_catalog.pg_type WHERE typtype = 'd' AND typnotnull
        UNION
        SELECT t.oid
        FROM not_null_domains base
        JOIN pg_catalog.pg_type t ON t.typtype = 'd' AND t.typbasetype = base.type
    )
    SELECT c.relname, a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod),
           (SELECT array_agg(v.enumlabel::text ORDER BY v.enumsortorder)
            FROM pg_catalog.pg_enum v WHERE v.enumtypid = e.enum),
           NOT (a.attnotnull OR c.relkind NOT IN ('v', 'm')
                AND a.atttypid IN (SELECT type FROM not_null_domains)),
           CASE WHEN a.attgenerated = '' THEN pg_catalog.pg_get_expr(d.adbin, d.adrelid) END,
           CASE WHEN a.attgenerated <> '' THEN pg_catalog.pg_get_expr(d.adbin, d.adrelid) END,
           pg_catalog.col_description(c.oid, a.attnum)
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
    LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum
    LEFT JOIN enum_types e ON e.type = a.atttypid
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('r', 'p', 'f', 'v', 'm')
      AND a.attnum > 0 AND NOT a.attisdropped
    ORDER BY c.relname, a.attnum";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const PRIMARY_KEYS: &str = "
    SELECT c.relname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.conkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = part.number
                 ORDER BY part.position)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE k.contype = 'p' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)";

/// `$1` schema, `$2` table or `NULL` for every table. A key to a partitioned table has one more
/// row for each partition, whose parent is the key itself.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT c.relname, k.conname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.conkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = part.number
                 ORDER BY part.position),
           NULLIF(target_schema.nspname, n.nspname), target.relname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.confkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = target.oid AND a.attnum = part.number
                 ORDER BY part.position)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_catalog.pg_class target ON target.oid = k.confrelid
    JOIN pg_catalog.pg_namespace target_schema ON target_schema.oid = target.relnamespace
    WHERE k.contype = 'f' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint parent
                      WHERE parent.oid = k.conparentid AND parent.conrelid = k.conrelid)
    ORDER BY c.relname, k.conname";

/// `$1` schema, `$2` table or `NULL` for every table. Primary keys are reported on their own.
/// A failed `CREATE UNIQUE INDEX CONCURRENTLY` leaves an invalid index, which guarantees nothing.
pub(super) const INDEXES: &str = "
    SELECT c.relname, i.relname,
           ARRAY(SELECT COALESCE(a.attname::text, pg_catalog.pg_get_indexdef(x.indexrelid, part, false))
                 FROM generate_series(1, x.indnkeyatts) AS part
                 LEFT JOIN pg_catalog.pg_attribute a
                   ON a.attrelid = c.oid AND a.attnum = x.indkey[part - 1]
                 ORDER BY part),
           x.indisunique AND x.indisvalid, x.indpred IS NOT NULL, NOT x.indisvalid
    FROM pg_catalog.pg_index x
    JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid
    JOIN pg_catalog.pg_class c ON c.oid = x.indrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE NOT x.indisprimary AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
    ORDER BY i.relname";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const CHECK_CONSTRAINTS: &str = "
    SELECT c.relname, k.conname, pg_catalog.pg_get_expr(k.conbin, k.conrelid)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE k.contype = 'c' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
    ORDER BY c.relname, k.conname";

/// 0 would mean no limit, and the server refuses more than an `i32` holds.
pub(super) fn set_statement_timeout(limit: Duration) -> String {
    format!("SET statement_timeout = '{}ms'", limit.as_millis().clamp(1, 0x7fff_ffff))
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN (FORMAT JSON) {statement}")
}

/// The server's version as a number, such as 160004.
pub(super) const SERVER_VERSION_NUMBER: &str = "SELECT current_setting('server_version_num')::int4";

/// Every right to write that the login role can use, itself or through `SET ROLE`. The first
/// column is 0 for a right beyond single objects, 1 for one object, 2 for a function that may or
/// may not write. `reads` names the rights that only read. Oid 10 is the role that owns the system
/// catalogs. A function counts when its author closed it to `PUBLIC` or when it runs as its owner.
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
        WHERE NOT a.attisdropped
        UNION ALL
        SELECT nspacl, nspowner, '{{USAGE}}', 'schema ' || quote_ident(nspname)
        FROM pg_catalog.pg_namespace
        UNION ALL
        SELECT datacl, datdba, '{{CONNECT,TEMPORARY}}', 'database ' || quote_ident(datname)
        FROM pg_catalog.pg_database
        UNION ALL
        SELECT spcacl, spcowner, '{{}}', 'tablespace ' || quote_ident(spcname)
        FROM pg_catalog.pg_tablespace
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
    ), owned (classid, objid, owner) AS (
        SELECT 'pg_catalog.pg_class'::regclass, oid, relowner FROM pg_catalog.pg_class
        WHERE relkind NOT IN ('i', 'I', 't', 'c')
        UNION ALL
        SELECT 'pg_catalog.pg_type'::regclass, t.oid, t.typowner FROM pg_catalog.pg_type t
        LEFT JOIN pg_catalog.pg_class c ON c.oid = t.typrelid
        WHERE coalesce(c.relkind, 'c') = 'c'
          AND NOT EXISTS (SELECT FROM pg_catalog.pg_type e WHERE e.typarray = t.oid)
        UNION ALL SELECT 'pg_catalog.pg_proc'::regclass, oid, proowner FROM pg_catalog.pg_proc
        UNION ALL SELECT 'pg_catalog.pg_operator'::regclass, oid, oprowner FROM pg_catalog.pg_operator
        UNION ALL SELECT 'pg_catalog.pg_opclass'::regclass, oid, opcowner FROM pg_catalog.pg_opclass
        UNION ALL SELECT 'pg_catalog.pg_opfamily'::regclass, oid, opfowner FROM pg_catalog.pg_opfamily
        UNION ALL SELECT 'pg_catalog.pg_collation'::regclass, oid, collowner FROM pg_catalog.pg_collation
        UNION ALL SELECT 'pg_catalog.pg_conversion'::regclass, oid, conowner FROM pg_catalog.pg_conversion
        UNION ALL SELECT 'pg_catalog.pg_language'::regclass, oid, lanowner FROM pg_catalog.pg_language
        UNION ALL SELECT 'pg_catalog.pg_namespace'::regclass, oid, nspowner FROM pg_catalog.pg_namespace
        UNION ALL SELECT 'pg_catalog.pg_database'::regclass, oid, datdba FROM pg_catalog.pg_database
        UNION ALL SELECT 'pg_catalog.pg_tablespace'::regclass, oid, spcowner FROM pg_catalog.pg_tablespace
        UNION ALL SELECT 'pg_catalog.pg_extension'::regclass, oid, extowner FROM pg_catalog.pg_extension
        UNION ALL SELECT 'pg_catalog.pg_foreign_data_wrapper'::regclass, oid, fdwowner FROM pg_catalog.pg_foreign_data_wrapper
        UNION ALL SELECT 'pg_catalog.pg_foreign_server'::regclass, oid, srvowner FROM pg_catalog.pg_foreign_server
        UNION ALL SELECT 'pg_catalog.pg_event_trigger'::regclass, oid, evtowner FROM pg_catalog.pg_event_trigger
        UNION ALL SELECT 'pg_catalog.pg_publication'::regclass, oid, pubowner FROM pg_catalog.pg_publication
        UNION ALL SELECT 'pg_catalog.pg_subscription'::regclass, oid, subowner FROM pg_catalog.pg_subscription
        UNION ALL SELECT 'pg_catalog.pg_statistic_ext'::regclass, oid, stxowner FROM pg_catalog.pg_statistic_ext
        UNION ALL SELECT 'pg_catalog.pg_ts_config'::regclass, oid, cfgowner FROM pg_catalog.pg_ts_config
        UNION ALL SELECT 'pg_catalog.pg_ts_dict'::regclass, oid, dictowner FROM pg_catalog.pg_ts_dict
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
    SELECT 0, 'rights of role ' || quote_ident(rolname) || ', which owns the system catalogs'
    FROM held
    WHERE oid = 10
    UNION
    SELECT 1, 'owner of ' || i.type || ' ' || i.identity
    FROM owned o
    JOIN held h ON h.oid = o.owner AND h.oid <> 10
    CROSS JOIN LATERAL pg_identify_object(o.classid, o.objid, 0) i
    WHERE coalesce(i.schema, '') NOT LIKE 'pg\\_temp%'
    UNION
    SELECT 1, 'owner of large objects'
    FROM pg_catalog.pg_largeobject_metadata l
    JOIN held h ON h.oid = l.lomowner AND h.oid <> 10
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
    SELECT CASE WHEN p.oid < 16384 THEN 1 ELSE 2 END,
           'EXECUTE on ' || CASE WHEN p.prosecdef THEN 'SECURITY DEFINER ' ELSE '' END
           || o.type || ' ' || o.identity
    FROM pg_catalog.pg_proc p
    LEFT JOIN pg_catalog.pg_init_privs closed
      ON closed.classoid = 'pg_catalog.pg_proc'::regclass AND closed.objoid = p.oid
     AND NOT EXISTS (SELECT FROM aclexplode(closed.initprivs) x WHERE x.grantee = 0)
    CROSS JOIN LATERAL pg_identify_object('pg_catalog.pg_proc'::regclass, p.oid, 0) o
    WHERE (p.prosecdef OR closed.objoid IS NOT NULL)
      AND p.proowner NOT IN (SELECT oid FROM held)
      AND p.prorettype NOT IN ('trigger'::regtype, 'event_trigger'::regtype)
      AND EXISTS (
          SELECT FROM aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) x
          JOIN held h ON h.oid = x.grantee
          WHERE p.prosecdef OR NOT EXISTS (
              SELECT FROM aclexplode(closed.initprivs) y WHERE y.grantee = x.grantee))
      AND NOT (p.oid < 16384 AND (p.proname LIKE 'pg\\_ls\\_%' OR p.proname IN (
          'pg_config', 'pg_current_logfile', 'pg_get_aios', 'pg_get_backend_memory_contexts',
          'pg_get_shmem_allocations', 'pg_get_shmem_allocations_numa', 'pg_hba_file_rules',
          'pg_ident_file_mappings', 'pg_read_binary_file', 'pg_read_file',
          'pg_replication_origin_oid', 'pg_replication_origin_progress',
          'pg_replication_origin_session_is_setup', 'pg_replication_origin_session_progress',
          'pg_show_all_file_settings', 'pg_show_replication_origin_status', 'pg_stat_file',
          'pg_stat_have_stats')))"
    )
}

/// Text that [`super::text`] reads back without loss. Matches the server's defaults, so it only
/// has an effect where a role or database changed them. The date field order is kept.
pub(super) const SET_EXACT_TEXT_OUTPUT: &str = "
    SET LOCAL datestyle = 'ISO';
    SET LOCAL bytea_output = 'hex';
    SET LOCAL extra_float_digits = 3";

/// The one portal the session holds, besides the unnamed one that runs this query.
pub(super) const PORTAL_NAME: &str =
    "SELECT pg_catalog.quote_ident(name) FROM pg_catalog.pg_cursors WHERE name <> ''";

/// `$1` type. No row when it is not an array type, although it may have elements.
pub(super) const ARRAY_DELIMITER: &str = "
    SELECT typdelim FROM pg_catalog.pg_type WHERE typarray = $1";

/// `portal` is a quoted name.
pub(super) fn skip_rows(portal: &str, count: usize) -> String {
    format!("MOVE FORWARD {count} IN {portal}")
}

/// `portal` is a quoted name. Without `count`, all rows that are left.
pub(super) fn fetch_rows(portal: &str, count: Option<usize>) -> String {
    let count = count.map_or_else(|| "ALL".to_string(), |count| count.to_string());
    format!("FETCH FORWARD {count} FROM {portal}")
}
