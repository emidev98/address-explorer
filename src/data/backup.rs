//! SQLite backup validation, export, restore, and reset.
//!
//! The browser worker uses the connection validators in this module after it
//! imports a database into its virtual filesystem. The native and server
//! builds additionally use the file-backed export/restore workflow below.

use super::migrations::CURRENT_SCHEMA_VERSION;
#[cfg(not(target_arch = "wasm32"))]
use super::Database;
use super::DatabaseError;
use rusqlite::Connection;
#[cfg(not(target_arch = "wasm32"))]
use rusqlite::MAIN_DB;
use std::collections::HashSet;

/// Tables every Address Explorer database must contain.
pub(crate) const APPLICATION_TABLES: [&str; 13] = [
    "addresses",
    "exchange_accounts",
    "exchange_categories",
    "exchange_transactions",
    "exchanges_types",
    "fiat_exchange_rates",
    "historical_prices",
    "setting",
    "transaction_inputs",
    "transaction_outputs",
    "transactions",
    "wallet_categories",
    "wallets_types",
];

/// True when `bytes` starts with the SQLite file header.
#[cfg(not(target_arch = "wasm32"))]
pub fn has_sqlite_header(bytes: &[u8]) -> bool {
    bytes.starts_with(b"SQLite format 3\0")
}

/// Column names of an application table, quoted for a fixed-schema copy.
#[cfg(target_arch = "wasm32")]
fn quoted_columns(connection: &Connection, table: &str) -> Result<String, DatabaseError> {
    let mut statement = connection.prepare(&format!("PRAGMA main.table_info({table})"))?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if names.is_empty() {
        return Err(DatabaseError::new(format!(
            "the encrypted database is missing table {table}"
        )));
    }
    Ok(names
        .into_iter()
        .map(|name| format!("\"{}\"", name.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(", "))
}

/// Copy every application table from a plaintext database into an encrypted
/// connection whose schema already exists.
///
/// SQLCipher and SQLite3MC both reject the backup API between plaintext and
/// encrypted databases, so the conversion uses one attached plaintext schema
/// and explicitly copies the fixed application tables. Data migrations are
/// cleared first because the target schema was created through the normal
/// migration list.
#[cfg(target_arch = "wasm32")]
pub(crate) fn copy_plaintext_into_encrypted(
    plaintext_path: &str,
    target: &mut Connection,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    let total = APPLICATION_TABLES.len() as u64;
    progress(0, Some(total));
    let escaped = plaintext_path.replace('\'', "''");
    target.pragma_update(None, "foreign_keys", false)?;
    let result = (|| -> Result<(), DatabaseError> {
        target.execute_batch(&format!(
            "ATTACH DATABASE '{}' AS plaintext KEY '';",
            escaped
        ))?;
        for table in APPLICATION_TABLES {
            target.execute(&format!("DELETE FROM main.{table}"), [])?; // allow-sql-format: fixed table allowlist.
        }
        let sequence_exists: i64 = target.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'sqlite_sequence'",
            [],
            |row| row.get(0),
        )?;
        if sequence_exists > 0 {
            target.execute("DELETE FROM main.sqlite_sequence", [])?;
        }
        let version: i32 =
            target.pragma_query_value(Some("plaintext"), "user_version", |row| row.get(0))?;
        for (index, table) in APPLICATION_TABLES.iter().enumerate() {
            let columns = quoted_columns(target, table)?;
            // allow-sql-format: tables come from APPLICATION_TABLES and columns from the schema.
            target.execute(
                &format!( // allow-sql-format: tables come from APPLICATION_TABLES and columns from the schema.
                    "INSERT INTO main.\"{table}\" ({columns}) SELECT {columns} FROM plaintext.\"{table}\""
                ),
                [],
            )?;
            progress(index as u64 + 1, Some(total));
        }
        target.pragma_update(None, "user_version", version)?;
        target.execute_batch("DETACH DATABASE plaintext;")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = target.execute_batch("DETACH DATABASE plaintext;");
    }
    target.pragma_update(None, "foreign_keys", true)?;
    result?;
    foreign_key_check(target)?;
    Ok(())
}

/// Run SQLite's integrity check and turn a failed check into a clear error.
pub fn integrity_check(connection: &Connection) -> Result<(), DatabaseError> {
    let result: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if result != "ok" {
        return Err(DatabaseError::new(format!(
            "the SQLite integrity check failed: {result}"
        )));
    }
    Ok(())
}

/// Table names created by removed experiments and tolerated in both live and
/// imported schemas.
const LEGACY_TABLES: &[&str] = &["hello_world"];

/// Compare the live object set with the canonical schema for `version`.
///
/// The same routine validates the live database and untrusted backups, so both
/// reject missing or altered tables, indexes, triggers, and views. Only the
/// named legacy tables may remain as extras.
fn validate_schema_objects(
    connection: &Connection,
    version: i32,
    allow_legacy: bool,
) -> Result<(), DatabaseError> {
    let expected = super::migrations::expected_schema(version)?;
    let actual_objects = schema_objects(connection)?;
    let expected_objects = schema_objects(&expected)?;
    for expected_object in &expected_objects {
        let actual = actual_objects
            .iter()
            .find(|actual| actual.0 == expected_object.0 && actual.1 == expected_object.1);
        if let Some(actual) = actual {
            if actual.3 != expected_object.3 {
                return Err(DatabaseError::new(format!(
                    "the schema object {} {} differs from the canonical schema",
                    expected_object.0, expected_object.1
                )));
            }
        }
    }
    if let Some(object) = actual_objects.difference(&expected_objects).next() {
        let legacy = object.0 == "table" && LEGACY_TABLES.contains(&object.1.as_str());
        if !legacy || !allow_legacy {
            return Err(DatabaseError::new(format!(
                "the database contains an unexpected schema object: {} {}",
                object.0, object.1
            )));
        }
    }
    let extras = actual_objects
        .difference(&expected_objects)
        .filter(|object| !(object.0 == "table" && LEGACY_TABLES.contains(&object.1.as_str())))
        .count();
    if extras > 0 {
        let object = actual_objects
            .difference(&expected_objects)
            .find(|object| !(object.0 == "table" && LEGACY_TABLES.contains(&object.1.as_str())))
            .ok_or_else(|| DatabaseError::new("the database schema differs"))?;
        return Err(DatabaseError::new(format!(
            "the database contains an unexpected schema object: {} {}",
            object.0, object.1
        )));
    }
    if let Some(object) = expected_objects.difference(&actual_objects).next() {
        return Err(DatabaseError::new(format!(
            "the database is missing a required schema object: {} {}",
            object.0, object.1
        )));
    }
    Ok(())
}

/// Verify that the database has the exact current object set and schema
/// version. Legacy experimental tables are tolerated.
pub fn validate_current_schema(connection: &Connection) -> Result<(), DatabaseError> {
    let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != CURRENT_SCHEMA_VERSION {
        return Err(DatabaseError::new(format!(
            "database schema version {version} does not match the supported version {CURRENT_SCHEMA_VERSION}"
        )));
    }
    validate_schema_objects(connection, CURRENT_SCHEMA_VERSION, true)
}

/// Compare an untrusted backup's schema with the canonical schema for its
/// declared `user_version`. Reject extra objects, missing objects, altered
/// views, virtual tables, and altered SQL.
pub fn validate_source_schema(connection: &Connection) -> Result<(), DatabaseError> {
    let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    validate_schema_objects(connection, version, true)
}

/// Rebuild the application data into a fresh, canonical database.
///
/// Only the fixed application table and column allowlists are copied. The
/// source schema is never used by the live connection, so malicious triggers,
/// views, expression indexes, and extra objects cannot persist.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn copy_application_data(
    source: &Connection,
    target: &mut Connection,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    let total = APPLICATION_TABLES.len() as u64;
    progress(0, Some(total));
    target.pragma_update(None, "foreign_keys", false)?;
    let transaction = target.transaction()?;
    let mut ignore_row_progress = |_: u64, _: Option<u64>| {};
    for (index, table) in APPLICATION_TABLES.iter().enumerate() {
        // The fresh target already contains seeded reference rows. A backup
        // replaces the application data, so clear the table first.
        // allow-sql-format: table comes from the fixed allowlist.
        transaction.execute(&format!("DELETE FROM \"{table}\""), [])?; // allow-sql-format: fixed allowlist.
        copy_table(source, &transaction, table, &mut ignore_row_progress)?;
        progress(index as u64 + 1, Some(total));
    }
    transaction.commit()?;
    target.pragma_update(None, "foreign_keys", true)?;
    foreign_key_check(target)
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn copy_table(
    source: &Connection,
    target: &rusqlite::Transaction<'_>,
    table: &str,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    progress(0, None);
    let source_columns = table_columns(source, table)?;
    let target_columns = table_columns(target, table)?;
    if source_columns.is_empty() || target_columns.is_empty() {
        return Err(DatabaseError::new(format!(
            "the backup is missing table {table}"
        )));
    }
    let columns = target_columns
        .iter()
        .filter(|column| source_columns.iter().any(|source| source == *column))
        .cloned()
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return Err(DatabaseError::new(format!(
            "the backup is missing every known column of {table}"
        )));
    }
    let quoted = columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    // allow-sql-format: table and column names come from the fixed schema.
    let select = format!("SELECT {quoted} FROM \"{table}\""); // allow-sql-format: fixed schema.
                                                              // allow-sql-format: table and column names come from the fixed schema.
    let placeholders = (1..=columns.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    // allow-sql-format: table and column names come from the fixed schema.
    let insert = format!("INSERT INTO \"{table}\" ({quoted}) VALUES ({placeholders})"); // allow-sql-format: fixed schema.

    let mut select_statement = source.prepare(&select)?;
    let mut insert_statement = target.prepare(&insert)?;
    let mut rows = select_statement.query([])?;
    let mut copied = 0u64;
    while let Some(row) = rows.next()? {
        let mut values = Vec::with_capacity(columns.len());
        for index in 0..columns.len() {
            values.push(row.get::<_, rusqlite::types::Value>(index)?);
        }
        insert_statement.execute(rusqlite::params_from_iter(values.iter()))?;
        copied += 1;
        progress(copied, None);
    }
    Ok(())
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn table_columns(connection: &Connection, table: &str) -> Result<Vec<String>, DatabaseError> {
    // allow-sql-format: table comes from the fixed APPLICATION_TABLES allowlist.
    let mut statement = connection.prepare(&format!("PRAGMA main.table_info(\"{table}\")"))?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

type SchemaObject = (String, String, String, Option<String>);

fn schema_objects(connection: &Connection) -> Result<HashSet<SchemaObject>, DatabaseError> {
    let mut statement = connection.prepare(
        "SELECT type, name, tbl_name, sql FROM sqlite_master
         WHERE name NOT LIKE 'sqlite_autoindex_%'",
    )?;
    let objects = statement
        .query_map([], |row| {
            let kind: String = row.get(0)?;
            let name: String = row.get(1)?;
            let table: String = row.get(2)?;
            let sql: Option<String> = row.get(3)?;
            let normalized = sql.map(|sql| sql.split_whitespace().collect::<Vec<_>>().join(" "));
            Ok((kind, name, table, normalized))
        })?
        .collect::<Result<HashSet<_>, _>>()?;
    for object in &objects {
        if !matches!(object.0.as_str(), "table" | "index" | "trigger" | "view") {
            return Err(DatabaseError::new(format!(
                "the backup contains unsupported schema object type {}",
                object.0
            )));
        }
    }
    Ok(objects)
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn quote_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

/// Verify that no foreign-key constraint is violated.
pub fn foreign_key_check(connection: &Connection) -> Result<(), DatabaseError> {
    let violations: i64 =
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if violations > 0 {
        return Err(DatabaseError::new(
            "the database has foreign-key violations",
        ));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
mod files {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    const BUSY_RETRIES: usize = 6;
    const BUSY_SLEEP: Duration = Duration::from_millis(100);

    /// Export a consistent, plaintext SQLite copy of the live database.
    ///
    /// SQLCipher's serializer decrypts the pages in memory, so an encrypted
    /// database produces the same portable plaintext backup as before.
    #[cfg(test)]
    pub fn export_to_bytes(database: &Database) -> Result<Vec<u8>, DatabaseError> {
        let connection = database.connection()?;
        let data = connection.serialize(MAIN_DB)?;
        let bytes = data.to_vec();
        if !has_sqlite_header(&bytes) {
            return Err(DatabaseError::new(
                "the exported database is not a valid SQLite file",
            ));
        }
        Ok(bytes)
    }

    /// Validate, upgrade, and restore a backup into the live database.
    ///
    /// The live database is backed up first. Any failure restores that safety
    /// copy so a rejected import never destroys the current data.
    #[allow(dead_code)]
    pub fn import_from_bytes(
        database: &Database,
        bytes: &[u8],
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), DatabaseError> {
        if bytes.is_empty() {
            return Err(DatabaseError::new("the selected SQLite file is empty"));
        }
        if !has_sqlite_header(bytes) {
            return Err(DatabaseError::new(
                "the selected file is not a SQLite database",
            ));
        }
        progress(0, None);

        let directory = temp_directory(database);
        fs::create_dir_all(&directory)?;
        let candidate = TempPath::new(directory.clone(), "import");
        fs::write(candidate.path(), bytes)?;
        validate_candidate(candidate.path())?;

        let safety = TempPath::new(directory, "before-import");
        let mut live = database.connection()?;
        backup_database(&live, safety.path(), &mut *progress)?;
        if let Err(error) = restore_database(&mut live, candidate.path(), &mut *progress) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        if let Err(error) = validate_current_schema(&live) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        if let Err(error) = foreign_key_check(&live) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        progress(1, Some(1));
        Ok(())
    }

    /// Replace the live database with a freshly migrated and seeded database.
    #[allow(dead_code)]
    pub fn reset_to_defaults(
        database: &Database,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), DatabaseError> {
        progress(0, None);
        let directory = temp_directory(database);
        fs::create_dir_all(&directory)?;
        let fresh = TempPath::new(directory.clone(), "reset");
        {
            let fresh_database = Database::open_path(fresh.path())?;
            let connection = fresh_database.connection()?;
            validate_current_schema(&connection)?;
        }

        let safety = TempPath::new(directory, "before-reset");
        let mut live = database.connection()?;
        backup_database(&live, safety.path(), &mut *progress)?;
        if let Err(error) = restore_database(&mut live, fresh.path(), &mut *progress) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        if let Err(error) = validate_current_schema(&live) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        if let Err(error) = foreign_key_check(&live) {
            let _ = restore_database(&mut live, safety.path(), &mut |_, _| {});
            return Err(error);
        }
        progress(1, Some(1));
        Ok(())
    }

    #[allow(dead_code)]
    fn validate_candidate(path: &Path) -> Result<(), DatabaseError> {
        precheck_candidate(path)?;
        let candidate = Database::open_path(path)?;
        let connection = candidate.connection()?;
        integrity_check(&connection)?;
        validate_current_schema(&connection)?;
        foreign_key_check(&connection)?;
        Ok(())
    }

    /// Reject files that are not an older or current Address Explorer backup
    /// before the migration runner gets a chance to create tables in them.
    #[allow(dead_code)]
    pub(crate) fn precheck_candidate(path: &Path) -> Result<(), DatabaseError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        precheck_connection(&connection)
    }

    /// Validate an already open plaintext backup connection.
    pub(crate) fn precheck_connection(connection: &Connection) -> Result<(), DatabaseError> {
        let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version <= 0 {
            return Err(DatabaseError::new(
                "the selected file is not an Address Explorer backup",
            ));
        }
        if version > CURRENT_SCHEMA_VERSION {
            return Err(DatabaseError::new(format!(
                "this backup was created by a newer Address Explorer version (schema {version}; this app supports {CURRENT_SCHEMA_VERSION})"
            )));
        }
        let has_setting: i64 = connection.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'setting'",
            [],
            |row| row.get(0),
        )?;
        if has_setting == 0 {
            return Err(DatabaseError::new(
                "the selected file is not an Address Explorer backup",
            ));
        }
        integrity_check(connection)?;
        Ok(())
    }

    #[allow(dead_code)]
    fn backup_database(
        connection: &Connection,
        path: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), DatabaseError> {
        progress(0, None);
        for attempt in 0..BUSY_RETRIES {
            match connection.backup(MAIN_DB, path, None) {
                Ok(()) => return Ok(()),
                Err(error) if is_busy(&error) && attempt + 1 < BUSY_RETRIES => {
                    std::thread::sleep(BUSY_SLEEP);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(DatabaseError::new(
            "the database stayed busy while preparing the backup",
        ))
    }

    #[allow(dead_code)]
    fn restore_database(
        connection: &mut Connection,
        path: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), DatabaseError> {
        let progress = std::cell::RefCell::new(progress);
        for attempt in 0..BUSY_RETRIES {
            let observer = |pages: rusqlite::backup::Progress| {
                if let Ok(mut callback) = progress.try_borrow_mut() {
                    report_backup_pages(&mut **callback, pages);
                }
            };
            match connection.restore(MAIN_DB, path, Some(observer)) {
                Ok(()) => return Ok(()),
                Err(error) if is_busy(&error) && attempt + 1 < BUSY_RETRIES => {
                    std::thread::sleep(BUSY_SLEEP);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(DatabaseError::new(
            "the database stayed busy while restoring the backup",
        ))
    }

    fn report_backup_pages(
        progress: &mut dyn FnMut(u64, Option<u64>),
        pages: rusqlite::backup::Progress,
    ) {
        if pages.pagecount > 0 {
            let total = pages.pagecount as u64;
            let remaining = pages.remaining.max(0) as u64;
            progress(total.saturating_sub(remaining), Some(total));
        } else {
            progress(0, None);
        }
    }

    #[allow(dead_code)]
    fn is_busy(error: &rusqlite::Error) -> bool {
        matches!(
            error,
            rusqlite::Error::SqliteFailure(code, _)
                if matches!(
                    code.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
        )
    }

    #[allow(dead_code)]
    fn temp_directory(database: &Database) -> PathBuf {
        if let Some(parent) = database.path().and_then(Path::parent) {
            if !parent.as_os_str().is_empty() {
                return parent.to_path_buf();
            }
        }
        std::env::temp_dir().join("address-explorer")
    }

    struct TempPath {
        path: PathBuf,
    }

    impl TempPath {
        fn new(directory: PathBuf, tag: &str) -> Self {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(
                ".address-explorer-{tag}-{}-{counter}.sqlite",
                std::process::id()
            ));
            let _ = fs::remove_file(&path);
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempPath {
        fn drop(&mut self) {
            remove_related_files(&self.path);
        }
    }

    fn remove_related_files(path: &Path) {
        let _ = fs::remove_file(path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut related = OsString::from(path.as_os_str());
            related.push(suffix);
            let _ = fs::remove_file(PathBuf::from(related));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub use files::export_to_bytes;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use files::precheck_connection;
#[cfg(test)]
pub use files::{import_from_bytes, reset_to_defaults};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::data::migrations;
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "address-explorer-backup-test-{}-{counter}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap(); // allow-unwrap: test setup.
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_database(path: &Path) -> Database {
        let mut connection = Connection::open(path).unwrap(); // allow-unwrap: test setup.
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut connection, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        Database::from_connection(connection)
    }

    fn setting(database: &Database, key: &str) -> Option<String> {
        database
            .connection()
            .unwrap()
            .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .ok()
    }

    #[test]
    fn fresh_test_database_has_every_required_table() {
        let directory = TestDir::new();
        let database = test_database(&directory.path().join("fresh.sqlite"));
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        validate_current_schema(&connection).unwrap(); // allow-unwrap: test setup.
        foreign_key_check(&connection).unwrap(); // allow-unwrap: test setup.
    }

    #[test]
    fn export_import_round_trips_rows() {
        let directory = TestDir::new();
        let source = test_database(&directory.path().join("source.sqlite"));
        source
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value) VALUES ('theme', 'forest')",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.

        let bytes = export_to_bytes(&source).unwrap(); // allow-unwrap: test setup.
        assert!(has_sqlite_header(&bytes));

        let target = test_database(&directory.path().join("target.sqlite"));
        let mut updates = Vec::new();
        let mut report = |completed: u64, total: Option<u64>| updates.push((completed, total));
        import_from_bytes(&target, &bytes, &mut report).unwrap(); // allow-unwrap: test setup.
        assert_eq!(setting(&target, "theme").as_deref(), Some("forest"));
        assert_eq!(updates.first(), Some(&(0, None)));
        assert_eq!(updates.last(), Some(&(1, Some(1))));
    }

    #[test]
    fn import_rejects_a_newer_schema_and_keeps_the_current_database() {
        let directory = TestDir::new();
        let source_path = directory.path().join("newer.sqlite");
        let source = test_database(&source_path);
        source
            .connection()
            .unwrap()
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap(); // allow-unwrap: test setup.
        drop(source);
        let bytes = std::fs::read(&source_path).unwrap(); // allow-unwrap: test setup.

        let target = test_database(&directory.path().join("target.sqlite"));
        target
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value) VALUES ('theme', 'ocean')",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        let error = import_from_bytes(&target, &bytes, &mut |_, _| {}).unwrap_err();
        assert!(error.to_string().contains("newer Address Explorer version"));
        assert_eq!(setting(&target, "theme").as_deref(), Some("ocean"));
    }

    #[test]
    fn import_rejects_missing_tables() {
        let directory = TestDir::new();
        let source_path = directory.path().join("missing.sqlite");
        let source = test_database(&source_path);
        source
            .connection()
            .unwrap()
            .execute_batch("DROP TABLE fiat_exchange_rates")
            .unwrap(); // allow-unwrap: test setup.
        drop(source);
        let bytes = std::fs::read(&source_path).unwrap(); // allow-unwrap: test setup.

        let target = test_database(&directory.path().join("target.sqlite"));
        let error = import_from_bytes(&target, &bytes, &mut |_, _| {}).unwrap_err();
        assert!(error
            .to_string()
            .contains("missing a required schema object"));
    }

    #[test]
    fn import_rejects_non_sqlite_input() {
        let directory = TestDir::new();
        let target = test_database(&directory.path().join("target.sqlite"));
        let error =
            import_from_bytes(&target, b"not a sqlite database", &mut |_, _| {}).unwrap_err();
        assert!(error.to_string().contains("not a SQLite database"));
    }

    #[test]
    fn schema_validation_rejects_triggers_and_extra_objects() {
        let mut connection = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut connection, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        validate_source_schema(&connection).unwrap(); // allow-unwrap: test setup.

        connection
            .execute_batch(
                "CREATE TRIGGER evil_addresses AFTER INSERT ON addresses
                 BEGIN UPDATE addresses SET description = 'tampered'; END;",
            )
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_source_schema(&connection).is_err());

        let mut extra = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        extra.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut extra, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        extra
            .execute_batch("CREATE TABLE attacker_payload (id INTEGER PRIMARY KEY)")
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_source_schema(&extra).is_err());

        let mut view = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        view.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut view, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        view.execute_batch("CREATE VIEW attacker_view AS SELECT address FROM addresses")
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_source_schema(&view).is_err());
    }

    #[test]
    fn current_schema_accepts_canonical_views_and_rejects_changes() {
        let mut connection = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut connection, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        validate_current_schema(&connection).unwrap(); // allow-unwrap: test setup.

        connection
            .execute_batch("CREATE TABLE hello_world (id INTEGER PRIMARY KEY)")
            .unwrap(); // allow-unwrap: test setup.
        validate_current_schema(&connection).unwrap(); // allow-unwrap: test setup.

        connection
            .execute_batch("CREATE VIEW attacker_view AS SELECT address FROM addresses")
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_current_schema(&connection)
            .unwrap_err() // allow-unwrap: test setup.
            .to_string()
            .contains("unexpected schema object: view attacker_view"));
        connection.execute_batch("DROP VIEW attacker_view").unwrap(); // allow-unwrap: test setup.

        connection
            .execute_batch("DROP VIEW v_exchange_ledger_price")
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_current_schema(&connection)
            .unwrap_err() // allow-unwrap: test setup.
            .to_string()
            .contains("missing a required schema object: view"));
        connection
            .execute_batch(
                "CREATE VIEW v_exchange_ledger_price AS
                 SELECT id AS transaction_id FROM exchange_transactions",
            )
            .unwrap(); // allow-unwrap: test setup.
        assert!(validate_current_schema(&connection)
            .unwrap_err() // allow-unwrap: test setup.
            .to_string()
            .contains("differs from the canonical schema"));
    }

    #[test]
    fn copying_application_data_never_copies_source_triggers() {
        let mut source = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        source.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut source, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        source
            .execute(
                "INSERT INTO setting (key, value) VALUES ('theme', 'forest')",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        source
            .execute_batch(
                "CREATE TRIGGER evil_setting AFTER INSERT ON setting
                 BEGIN UPDATE setting SET value = 'tampered'; END;",
            )
            .unwrap(); // allow-unwrap: test setup.

        let mut target = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        target.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut target, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let mut updates = Vec::new();
        let mut report = |completed: u64, total: Option<u64>| updates.push((completed, total));
        copy_application_data(&source, &mut target, &mut report).unwrap(); // allow-unwrap: test setup.
        assert_eq!(updates.first(), Some(&(0, Some(13))));
        assert_eq!(updates.last(), Some(&(13, Some(13))));
        assert_eq!(updates.len(), 14);

        let trigger_count: i64 = target
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = 'evil_setting'",
                [],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(trigger_count, 0);
        let theme: String = target
            .query_row("SELECT value FROM setting WHERE key = 'theme'", [], |row| {
                row.get(0)
            })
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(theme, "forest");
    }

    #[test]
    fn copy_table_reports_processed_rows() {
        let mut source = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        source.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut source, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        source
            .execute(
                "INSERT INTO setting (key, value) VALUES ('theme', 'forest'), ('other', '1')",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        let mut target = Connection::open_in_memory().unwrap(); // allow-unwrap: test setup.
        target.pragma_update(None, "foreign_keys", true).unwrap(); // allow-unwrap: test setup.
        migrations::run_migrations(&mut target, false, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let mut updates = Vec::new();
        let transaction = target.transaction().unwrap(); // allow-unwrap: test setup.
        let mut report = |completed: u64, total: Option<u64>| updates.push((completed, total));
        copy_table(&source, &transaction, "setting", &mut report).unwrap(); // allow-unwrap: test setup.
        transaction.commit().unwrap(); // allow-unwrap: test setup.
        assert_eq!(updates, vec![(0, None), (1, None), (2, None)]);
    }

    #[test]
    fn reset_replaces_user_rows_with_defaults() {
        let directory = TestDir::new();
        let database = test_database(&directory.path().join("reset.sqlite"));
        database
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value) VALUES ('theme', 'forest')",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        reset_to_defaults(&database, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        assert_eq!(setting(&database, "theme"), None);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        validate_current_schema(&connection).unwrap(); // allow-unwrap: test setup.
    }
}
