//! One-way import of an existing OpenWhispr database.
//!
//! An OpenWhispr `transcriptions.db` is a *foreign* database, not an older
//! version of this one, so it gets an importer rather than a migration. Four
//! properties follow from that, and each is tested:
//!
//! * **The source connection is read-only.** `SQLITE_OPEN_READONLY` prevents
//!   changes to its notes and settings, and the main file and its `-wal` are
//!   left byte for byte. Reading a WAL database still writes to its `-shm`
//!   wal-index: a reader takes a reader mark there. Measured on 2026-12-05
//!   (KNEG-507): one import changed one byte of a 32 KiB `-shm`, offset 104,
//!   the second reader mark, set to the WAL's frame count. The index holds no
//!   user data and is rebuilt by SQLite. A test holds the change to the five
//!   four-byte reader marks. Deleting the target lets the user try again.
//!
//! * **The source column set is introspected, not assumed.** Upstream's schema
//!   is whatever seventy conditional `ALTER TABLE` statements happened to
//!   achieve on that machine, so `pragma table_info` is the only reliable way to
//!   know what is there. A column we want but the source lacks is skipped; a
//!   column the source has but we do not want is reported as dropped.
//!
//! * **Cloud and sync columns are dropped, not carried.** They are simply absent
//!   from the copy plan, so there is no code path that could bring one across.
//!
//! * **Plaintext OAuth tokens are relocated into the OS credential store.**
//!   Upstream keeps `google_calendar_tokens.refresh_token` as a plaintext SQLite
//!   column. Importing that faithfully would import the defect. The importer
//!   moves the token and leaves a slot name behind.
//!
//! Dynamic SQL note: names from [`COPY_PLAN`] are interpolated into copy
//! statements as before. A source-supplied table name reaches exactly one
//! statement: a `SELECT count(*)` in [`count_source_table`], quoted as a SQLite
//! identifier, on the source connection opened read-only. Other source names
//! are used for set membership or bound parameters, never query text.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use futures::TryStreamExt;
use kw_security::{CredentialStore, KeyRef, Secret};
use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row as _, SqlitePool, TypeInfo as _, ValueRef as _};
use ts_rs::TS;

use crate::{Db, StorageError};

/// Which tables are copied, in dependency order, and which columns of each.
///
/// Everything not listed is deliberately left behind. That includes the `spaces`,
/// `pending_vector_purges`, `optimistic_folder_delete_rows`, and
/// `note_speaker_embeddings` tables, every
/// cloud and sync column, and the two token tables (handled by
/// [`plan_credential_relocation`] instead). The report lists tables left behind
/// with their row counts, excluding relocated tokens and derived search data.
const COPY_PLAN: &[(&str, &[&str])] = &[
    (
        "folders",
        &[
            "id",
            "name",
            "is_default",
            "sort_order",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "notes",
        &[
            "id",
            "title",
            "content",
            "note_type",
            "source_file",
            "audio_duration_seconds",
            "enhanced_content",
            "enhancement_prompt",
            "enhanced_at_content_hash",
            "folder_id",
            "transcript",
            "calendar_event_id",
            "participants",
            "diarization_enabled",
            "expected_speaker_count",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "transcriptions",
        &[
            "id",
            "text",
            "raw_text",
            "timestamp",
            "created_at",
            "has_audio",
            "audio_duration_ms",
            "provider",
            "model",
            "status",
            "error_message",
            "error_code",
            "route_kind",
        ],
    ),
    (
        "custom_dictionary",
        &["id", "word", "source", "created_at", "updated_at"],
    ),
    (
        "snippets",
        &["id", "trigger", "replacement", "created_at", "updated_at"],
    ),
    (
        "actions",
        &[
            "id",
            "name",
            "description",
            "prompt",
            "icon",
            "is_builtin",
            "sort_order",
            "translation_key",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "agent_conversations",
        &[
            "id",
            "title",
            "archived_at",
            "note_id",
            "folder_id",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "agent_messages",
        &[
            "id",
            "conversation_id",
            "role",
            "content",
            "metadata",
            "created_at",
        ],
    ),
    (
        "speaker_profiles",
        &[
            "id",
            "display_name",
            "email",
            "embedding",
            "sample_count",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "speaker_mappings",
        &["note_id", "speaker_id", "profile_id", "display_name"],
    ),
    (
        "google_calendars",
        &[
            "id",
            "summary",
            "description",
            "background_color",
            "is_selected",
            "is_primary",
            "sync_token",
            "account_email",
            "created_at",
        ],
    ),
    (
        "microsoft_calendars",
        &[
            "id",
            "summary",
            "background_color",
            "is_selected",
            "is_primary",
            "sync_token",
            "sync_token_expires_at",
            "account_email",
            "created_at",
        ],
    ),
    (
        "apple_calendars",
        &["id", "title", "color", "source_name", "created_at"],
    ),
    (
        "calendar_events",
        &[
            "id",
            "calendar_id",
            "provider",
            "summary",
            "start_time",
            "end_time",
            "is_all_day",
            "status",
            "hangout_link",
            "conference_data",
            "organizer_email",
            "attendees_count",
            "attendees",
            "synced_at",
        ],
    ),
    (
        "contacts",
        &["email", "display_name", "created_at", "updated_at"],
    ),
];

/// Tables that must be empty in the target before an import may run.
///
/// Row ids are preserved so foreign keys survive the copy, which is only safe
/// into a fresh database. Refusing is better than silently remapping.
///
/// **The rule, which is exact in both directions.** This is every [`COPY_PLAN`]
/// table whose ids SQLite hands out — every one declared
/// `INTEGER PRIMARY KEY AUTOINCREMENT` — and no others. A table with a natural
/// or composite key has no surrogate id to collide and is deliberately absent:
/// `contacts` is keyed by `email`, `speaker_mappings` by `(note_id, speaker_id)`,
/// and the four calendar
/// tables by a provider-supplied `TEXT` id. The two token tables are here and
/// not in `COPY_PLAN` because [`relocate_calendar_tokens`] handles them
/// separately; they are autoincrement all the same.
///
/// The correspondence held exactly and was written down nowhere until
/// 2026-09-01, which made it a coincidence waiting to be broken by whoever
/// added the next table to either list.
/// `must_be_empty_is_exactly_the_autoincrement_tables` now fails if one list
/// gains a table and the other does not.
const MUST_BE_EMPTY: &[&str] = &[
    "folders",
    "notes",
    "transcriptions",
    "custom_dictionary",
    "snippets",
    "actions",
    "agent_conversations",
    "agent_messages",
    "speaker_profiles",
    "google_calendar_tokens",
    "microsoft_calendar_tokens",
];

/// What one table's copy achieved.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct TableReport {
    pub table: String,
    /// Rows written.
    pub copied: u64,
    /// Rows the source had that could not be written, almost always because
    /// they referenced a row that was itself not imported.
    pub skipped: u64,
    /// Source rows deleted in OpenWhispr and excluded from the copy.
    pub deleted_left_out: u64,
    /// Columns this importer wanted that the source did not have.
    pub absent_columns: Vec<String>,
    /// Columns the source had that were deliberately not copied.
    pub dropped_columns: Vec<String>,
    /// Why the first skipped row was skipped. A count on its own tells the user
    /// nothing they can act on.
    pub skip_reason: Option<String>,
}

/// A source table deliberately not copied, excluding tokens and derived search data.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct LeftBehindTable {
    pub table: String,
    /// Source rows; zero can also mean the table could not be counted.
    pub rows: u64,
}

/// A token moved out of SQLite and into the OS credential store.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct RelocatedCredential {
    /// The source table it came from.
    pub source_table: String,
    /// The account it belongs to, so the user can recognise it.
    pub account: String,
    /// The credential-store slot it now lives in.
    pub slot: String,
}

/// The outcome of an import.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub source: PathBuf,
    pub tables: Vec<TableReport>,
    pub relocated_credentials: Vec<RelocatedCredential>,
    /// Tables named in the copy plan that the source did not have at all.
    pub absent_tables: Vec<String>,
    /// Source tables not copied, sorted by name, excluding tokens and derived search data.
    pub left_behind_tables: Vec<LeftBehindTable>,
    /// Rows in `notes_fts` after the import. The triggers populate it as notes
    /// are inserted, so this is an assertion that they fired, not a rebuild.
    pub fts_rows: i64,
}

impl ImportReport {
    #[must_use]
    pub fn total_copied(&self) -> u64 {
        self.tables.iter().map(|t| t.copied).sum()
    }

    #[must_use]
    pub fn total_skipped(&self) -> u64 {
        self.tables.iter().map(|t| t.skipped).sum()
    }
}

/// A single SQLite value, carried from source to target without needing to know
/// the column's declared type.
#[derive(Debug, Clone, PartialEq)]
enum Cell {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// Import `source` into `target`.
///
/// `credentials` receives any OAuth tokens found in the source. Pass a
/// `MemoryCredentialStore` to see what an import would move without touching the
/// real keychain.
pub async fn from_openwhispr(
    target: &Db,
    source: &Path,
    credentials: &dyn CredentialStore,
) -> Result<ImportReport, StorageError> {
    if !source.exists() {
        return Err(StorageError::Import(format!(
            "no database at {}",
            source.display()
        )));
    }

    ensure_target_is_empty(target.pool()).await?;

    let src = open_source_read_only(source).await?;
    let src_tables = table_names(&src).await?;
    let left_behind_tables = left_behind_tables(&src, &src_tables).await?;

    // One transaction on one connection, for two reasons. An import is
    // all-or-nothing, so a failure halfway must not leave a half-populated
    // database. And in WAL mode a pool of writers racing each other over
    // thousands of single-row inserts hits SQLITE_BUSY_SNAPSHOT, which
    // busy_timeout does not help with because the snapshot has to be restarted
    // rather than waited on.
    //
    // IMMEDIATE, and the empty check asked again inside it (KNEG-604): the
    // check above ran before any lock, and a deferred transaction takes the
    // write lock only at its first insert, so a folder or note written in
    // between took a source row's id. Now nothing else can write from the
    // check to the commit.
    let mut tx = target.pool().begin_with("BEGIN IMMEDIATE").await?;
    ensure_empty_on(&mut tx).await?;

    let mut tables = Vec::new();
    let mut absent_tables = Vec::new();

    for (table, wanted) in COPY_PLAN {
        if !src_tables.contains(*table) {
            absent_tables.push((*table).to_owned());
            continue;
        }
        tables.push(copy_table(&src, &mut tx, table, wanted).await?);
    }

    let pending = plan_credential_relocation(&src, &mut tx, &src_tables).await?;

    let fts_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notes_fts")
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;
    src.close().await;

    // Secrets are written only once the database is committed. The failure this
    // orders correctly: a committed row pointing at a slot that was never
    // written costs the user one re-authentication, whereas a secret written for
    // an import that then rolled back would sit in the keychain unreferenced.
    let mut relocated = Vec::with_capacity(pending.len());
    for item in pending {
        credentials
            .set(&item.slot, &item.secret)
            .map_err(|e| {
                StorageError::Import(format!(
                    "the database imported, but storing the {} credential failed ({e}).                      Reconnect that calendar in settings.",
                    item.record.source_table
                ))
            })?;
        relocated.push(item.record);
    }

    let report = ImportReport {
        source: source.to_path_buf(),
        tables,
        relocated_credentials: relocated,
        absent_tables,
        left_behind_tables,
        fts_rows,
    };

    tracing::info!(
        copied = report.total_copied(),
        skipped = report.total_skipped(),
        credentials = report.relocated_credentials.len(),
        "import complete"
    );

    Ok(report)
}

/// A credential found in the source, ready to write once the import commits.
struct PendingCredential {
    slot: KeyRef,
    secret: Secret,
    record: RelocatedCredential,
}

/// Pin SQLite's read snapshot while the native picker copies authorized file handles.
pub async fn hold_picker_read_transaction(
    path: &Path,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, StorageError> {
    let pool = open_source_read_only(path).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT rootpage FROM sqlite_schema LIMIT 1")
        .fetch_optional(&mut *tx)
        .await?;
    Ok(tx)
}

/// Refuse a database whose `-wal` was written for another page size.
///
/// SQLite before 3.54.0 can answer a query on such a pair with stale bytes of
/// this process's memory (RUSTSEC-2026-0459), and the bundled SQLite is older.
/// An import is the one place a database another program wrote is opened. SQLite
/// never writes such a pair, because the page size is fixed while in WAL mode.
fn refuse_mismatched_wal(path: &Path) -> Result<(), StorageError> {
    let unreadable =
        |e: std::io::Error| StorageError::Import(format!("could not read {}: {e}", path.display()));
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let Some(header) = first_bytes::<100>(path).map_err(unreadable)? else {
        return Ok(()); // Too short to be a database. SQLite says so.
    };
    let Some(wal) = first_bytes::<32>(Path::new(&wal)).map_err(unreadable)? else {
        return Ok(()); // No WAL, or none with a header.
    };
    let [.., high, low] = *header.first_chunk::<18>().unwrap_or(&[0; 18]);
    // The database header stores 65536, which does not fit, as 1.
    let page = match u16::from_be_bytes([high, low]) {
        1 => 65_536,
        size => u32::from(size),
    };
    let [.., a, b, c, d] = *wal.first_chunk::<12>().unwrap_or(&[0; 12]);
    if u32::from_be_bytes([a, b, c, d]) != page {
        return Err(StorageError::Import(format!(
            "{} and its -wal file do not belong together",
            path.display()
        )));
    }
    Ok(())
}

/// The first `N` bytes of a file, or `None` when it is missing or shorter.
fn first_bytes<const N: usize>(path: &Path) -> std::io::Result<Option<[u8; N]>> {
    use std::io::{ErrorKind, Read as _};
    let mut bytes = [0; N];
    match std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut bytes)) {
        Ok(()) => Ok(Some(bytes)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::UnexpectedEof) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn open_source_read_only(path: &Path) -> Result<SqlitePool, StorageError> {
    refuse_mismatched_wal(path)?;
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .row_buffer_size(1)
        .create_if_missing(false)
        .foreign_keys(false);

    SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                let mut handle = connection.lock_handle().await?;
                // SAFETY: SQLx grants exclusive access to this live connection.
                // SQLite enforces the encoded row limit before sending data to Rust.
                unsafe {
                    libsqlite3_sys::sqlite3_limit(
                        handle.as_raw_handle().as_ptr(),
                        libsqlite3_sys::SQLITE_LIMIT_LENGTH,
                        32 * 1024 * 1024,
                    );
                }
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .map_err(|e| {
            StorageError::Import(format!(
                "could not open {} read-only ({e}). If OpenWhispr is running, close it first: \
                 a database left in WAL mode may need recovery before it can be read.",
                path.display()
            ))
        })
}

pub async fn ensure_target_is_empty(pool: &SqlitePool) -> Result<(), StorageError> {
    let mut connection = pool.acquire().await?;
    ensure_empty_on(&mut connection).await
}

/// [`ensure_target_is_empty`] on one connection, so the import can ask it inside
/// the transaction that writes (KNEG-604).
async fn ensure_empty_on(connection: &mut sqlx::SqliteConnection) -> Result<(), StorageError> {
    for table in MUST_BE_EMPTY {
        // Safe interpolation: `table` is from the MUST_BE_EMPTY constant.
        let sql = format!("SELECT count(*) FROM {table}");
        let n: i64 = sqlx::query_scalar(&sql).fetch_one(&mut *connection).await?;
        if n > 0 {
            // A note in Trash is still a row whose id an import would collide
            // with (KNEG-401), so it counts, and the refusal says where it is.
            let in_trash = if *table == "notes" {
                let trashed: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM notes WHERE trashed_at IS NOT NULL")
                        .fetch_one(&mut *connection)
                        .await?;
                if trashed > 0 {
                    format!(
                        ", {trashed} of them in Trash, where notes count until the Trash is \
                         emptied"
                    )
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            return Err(StorageError::Import(format!(
                "the target database already has {n} row(s) in {table}{in_trash}. \
                 An import preserves row ids so foreign keys survive, which is only \
                 safe into a fresh database. Import before adding your own data."
            )));
        }
    }
    Ok(())
}

async fn table_names(pool: &SqlitePool) -> Result<BTreeSet<String>, StorageError> {
    let mut rows = sqlx::query(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch(pool);
    let mut set = BTreeSet::new();
    while let Some(row) = rows.try_next().await? {
        let name: String = row.try_get("name")?;
        if set.len() >= 4096 || name.len() > 1024 {
            return Err(StorageError::Import(
                "source database schema exceeds the import limit".into(),
            ));
        }
        set.insert(name);
    }
    Ok(set)
}

fn quote_sqlite_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The only query text that receives a source-supplied identifier.
async fn count_source_table(src: &SqlitePool, table: &str) -> u64 {
    let sql = format!("SELECT count(*) FROM {}", quote_sqlite_identifier(table));
    match sqlx::query_scalar::<_, i64>(&sql).fetch_one(src).await {
        Ok(rows) => rows as u64,
        Err(error) => {
            tracing::warn!(table, %error, "source table could not be counted; reporting zero rows");
            0
        }
    }
}

async fn left_behind_tables(
    src: &SqlitePool,
    names: &BTreeSet<String>,
) -> Result<Vec<LeftBehindTable>, StorageError> {
    let virtual_tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_schema WHERE type='table' AND upper(ltrim(sql)) LIKE 'CREATE VIRTUAL TABLE%' LIMIT 4097"
    ).fetch_all(src).await?;
    if virtual_tables.len() > 4096 {
        return Err(StorageError::Import(
            "source database schema exceeds the import limit".into(),
        ));
    }
    let mut result = Vec::new();
    for name in names {
        if COPY_PLAN.iter().any(|(table, _)| *table == name)
            || matches!(
                name.as_str(),
                "google_calendar_tokens" | "microsoft_calendar_tokens"
            )
            || virtual_tables
                .iter()
                .any(|table| name == table || name.starts_with(&format!("{table}_")))
        {
            continue;
        }
        result.push(LeftBehindTable {
            table: name.clone(),
            rows: count_source_table(src, name).await,
        });
    }
    Ok(result)
}

async fn column_names(pool: &SqlitePool, table: &str) -> Result<BTreeSet<String>, StorageError> {
    let mut rows = sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info(?)")
        .bind(table)
        .fetch(pool);
    let mut set = BTreeSet::new();
    while let Some(name) = rows.try_next().await? {
        if name.len() > 1024 {
            return Err(StorageError::Import(
                "source column name exceeds the import limit".into(),
            ));
        }
        set.insert(name);
    }
    Ok(set)
}

async fn copy_table(
    src: &SqlitePool,
    dst: &mut sqlx::SqliteConnection,
    table: &str,
    wanted: &[&str],
) -> Result<TableReport, StorageError> {
    let present = column_names(src, table).await?;
    // `table` comes from COPY_PLAN, just like the copy query below.
    let deleted_left_out = if present.contains("deleted_at") {
        let sql = format!("SELECT count(*) FROM {table} WHERE deleted_at IS NOT NULL");
        sqlx::query_scalar::<_, i64>(&sql).fetch_one(src).await? as u64
    } else {
        0
    };

    let columns: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|c| present.contains(*c))
        .collect();
    let absent_columns: Vec<String> = wanted
        .iter()
        .filter(|c| !present.contains(**c))
        .map(|c| (*c).to_owned())
        .collect();
    let dropped_columns: Vec<String> = present
        .iter()
        .filter(|c| !wanted.contains(&c.as_str()))
        .cloned()
        .collect();

    if columns.is_empty() {
        return Ok(TableReport {
            table: table.to_owned(),
            copied: 0,
            skipped: 0,
            deleted_left_out,
            absent_columns,
            dropped_columns,
            skip_reason: None,
        });
    }

    // Upstream soft-deletes rather than deleting. A row the user deleted in
    // OpenWhispr must not reappear here.
    let filter = if present.contains("deleted_at") {
        " WHERE deleted_at IS NULL"
    } else {
        ""
    };

    let select = format!("SELECT {} FROM {table}{filter}", columns.join(", "));
    let placeholders = vec!["?"; columns.len()].join(", ");
    let insert = format!(
        "INSERT INTO {table} ({}) VALUES ({placeholders})",
        columns.join(", ")
    );

    let mut rows = sqlx::query(&select).fetch(src);

    let mut copied = 0_u64;
    let mut skipped = 0_u64;
    let mut first_skip_reason: Option<String> = None;

    while let Some(row) = rows.try_next().await.map_err(|e| {
        StorageError::Import(format!("reading {table} from the source database: {e}"))
    })? {
        let cells = read_row(&row)?;
        for (name, cell) in columns.iter().zip(&cells) {
            let numeric_key = (*name == "id" && MUST_BE_EMPTY.contains(&table))
                || matches!(
                    *name,
                    "note_id" | "folder_id" | "conversation_id" | "profile_id"
                );
            // Leave half of JavaScript's exact integer range for future local IDs.
            const MAX_IMPORTED_ID: i64 = (1_i64 << 52) - 1;
            if numeric_key && !matches!(cell, Cell::Null | Cell::Int(1..=MAX_IMPORTED_ID)) {
                return Err(StorageError::Import(format!(
                    "unsupported numeric identifier in {table}.{name}"
                )));
            }
        }

        let mut q = sqlx::query(&insert);
        for cell in &cells {
            q = match cell {
                Cell::Null => q.bind(Option::<String>::None),
                Cell::Int(v) => q.bind(*v),
                Cell::Real(v) => q.bind(*v),
                Cell::Text(v) => q.bind(v.clone()),
                Cell::Blob(v) => q.bind(v.clone()),
            };
        }

        // Per-row inserts so one unsatisfiable foreign key -- a note whose
        // folder was soft-deleted, say -- costs that row and not the import.
        match q.execute(&mut *dst).await {
            Ok(_) => copied += 1,
            Err(err) => {
                skipped += 1;
                if first_skip_reason.is_none() {
                    first_skip_reason = Some(err.to_string());
                }
            }
        }
    }

    if skipped > 0 {
        tracing::warn!(
            table,
            skipped,
            reason = first_skip_reason.as_deref().unwrap_or("unknown"),
            "some rows could not be imported"
        );
    }

    Ok(TableReport {
        table: table.to_owned(),
        copied,
        skipped,
        deleted_left_out,
        absent_columns,
        dropped_columns,
        skip_reason: first_skip_reason,
    })
}

/// Read a row into type-erased cells.
fn read_row(row: &sqlx::sqlite::SqliteRow) -> Result<Vec<Cell>, StorageError> {
    let mut cells = Vec::with_capacity(row.columns().len());

    for i in 0..row.columns().len() {
        let raw = row.try_get_raw(i)?;
        if raw.is_null() {
            cells.push(Cell::Null);
            continue;
        }

        // The storage class of the value, which is what matters for copying;
        // SQLite columns have no enforced type.
        let cell = match raw.type_info().name() {
            "INTEGER" | "BOOLEAN" => Cell::Int(row.try_get::<i64, _>(i)?),
            "REAL" => Cell::Real(row.try_get::<f64, _>(i)?),
            "BLOB" => Cell::Blob(row.try_get::<Vec<u8>, _>(i)?),
            // TEXT, and anything unexpected: text is the lossless fallback,
            // since SQLite will convert on the way in if the target column has
            // a numeric affinity.
            _ => Cell::Text(row.try_get::<String, _>(i)?),
        };
        cells.push(cell);
    }

    Ok(cells)
}

/// Take calendar OAuth tokens out of the source and write the *references* into
/// the target, returning the secrets for the caller to store once the import is
/// committed.
///
/// Upstream stores `access_token` and `refresh_token` as plaintext columns. Here
/// the pair is serialised as JSON into one credential slot and SQLite keeps only
/// the slot name.
async fn plan_credential_relocation(
    src: &SqlitePool,
    dst: &mut sqlx::SqliteConnection,
    src_tables: &BTreeSet<String>,
) -> Result<Vec<PendingCredential>, StorageError> {
    let mut pending = Vec::new();
    let mut credential_bytes = 0_usize;

    for (table, email_column, slot_prefix) in [
        ("google_calendar_tokens", "google_email", "calendar-google"),
        (
            "microsoft_calendar_tokens",
            "microsoft_email",
            "calendar-microsoft",
        ),
    ] {
        if !src_tables.contains(table) {
            continue;
        }

        let present = column_names(src, table).await?;
        if !present.contains(email_column) {
            continue;
        }

        // Only the columns that exist; upstream added some of these over time.
        let has = |c: &str| present.contains(c);
        let select = format!(
            "SELECT {email_column}{}{}{}{} FROM {table} ORDER BY rowid",
            if has("access_token") {
                ", access_token"
            } else {
                ""
            },
            if has("refresh_token") {
                ", refresh_token"
            } else {
                ""
            },
            if has("expires_at") {
                ", expires_at"
            } else {
                ""
            },
            if has("scope") { ", scope" } else { "" },
        );

        let mut rows = sqlx::query(&select).fetch(src);
        let mut position = 0_u64;
        while let Some(row) = rows.try_next().await? {
            position += 1;
            let email: String = row.try_get(email_column)?;

            // The slot name is derived from position, not from the address: an
            // email address contains characters a credential slot may not.
            let slot_name = format!("{slot_prefix}-{position}");
            let Some(slot) = KeyRef::new(&slot_name) else {
                return Err(StorageError::Import(format!(
                    "derived an invalid slot name {slot_name}"
                )));
            };

            let mut bundle = serde_json::Map::new();
            if has("access_token") {
                if let Ok(Some(v)) = row.try_get::<Option<String>, _>("access_token") {
                    bundle.insert("access_token".into(), v.into());
                }
            }
            if has("refresh_token") {
                if let Ok(Some(v)) = row.try_get::<Option<String>, _>("refresh_token") {
                    bundle.insert("refresh_token".into(), v.into());
                }
            }

            if bundle.is_empty() {
                tracing::info!(table, "a token row held no token; nothing to relocate");
                continue;
            }

            let encoded = serde_json::Value::Object(bundle).to_string();
            credential_bytes = credential_bytes
                .saturating_add(encoded.len())
                .saturating_add(email.len());
            if pending.len() >= 1024 || credential_bytes > 4 * 1024 * 1024 {
                return Err(StorageError::Import(
                    "calendar credential import exceeds its storage budget".into(),
                ));
            }

            let expires_at: i64 = if has("expires_at") {
                row.try_get::<Option<i64>, _>("expires_at")?.unwrap_or(0)
            } else {
                0
            };
            let scope: String = if has("scope") {
                row.try_get::<Option<String>, _>("scope")?
                    .unwrap_or_default()
            } else {
                String::new()
            };

            let insert = format!(
                "INSERT INTO {table} ({email_column}, token_ref, expires_at, scope) VALUES (?, ?, ?, ?)"
            );
            sqlx::query(&insert)
                .bind(&email)
                .bind(slot.slot())
                .bind(expires_at)
                .bind(&scope)
                .execute(&mut *dst)
                .await?;

            pending.push(PendingCredential {
                slot,
                secret: Secret::new(encoded),
                record: RelocatedCredential {
                    source_table: table.to_owned(),
                    account: email,
                    slot: slot_name,
                },
            });
        }
    }

    Ok(pending)
}

/// Which source columns were dropped, across every table, as one map. Handy for
/// the import summary the UI shows.
#[must_use]
pub fn dropped_by_table(report: &ImportReport) -> BTreeMap<String, Vec<String>> {
    report
        .tables
        .iter()
        .filter(|t| !t.dropped_columns.is_empty())
        .map(|t| (t.table.clone(), t.dropped_columns.clone()))
        .collect()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use kw_security::MemoryCredentialStore;
    use sqlx::Executor as _;

    /// Build a source database shaped like a real OpenWhispr install: the full
    /// cloud-column set present, some rows soft-deleted, plaintext OAuth tokens.
    async fn openwhispr_fixture(path: &Path) -> SqlitePool {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();

        pool.execute(
            r"
            CREATE TABLE folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                is_default INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                client_folder_id TEXT,
                cloud_id TEXT,
                sync_status TEXT DEFAULT 'pending',
                deleted_at TEXT,
                space_id INTEGER,
                left_team INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME
            );
            CREATE TABLE notes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL DEFAULT 'Untitled Note',
                content TEXT NOT NULL DEFAULT '',
                note_type TEXT NOT NULL DEFAULT 'personal',
                enhanced_content TEXT,
                folder_id INTEGER,
                transcript TEXT,
                audio_duration_seconds REAL,
                cloud_id TEXT,
                client_note_id TEXT,
                sync_status TEXT DEFAULT 'pending',
                deleted_at TEXT,
                is_shared INTEGER NOT NULL DEFAULT 0,
                share_token TEXT,
                space_id INTEGER,
                owner_user_id TEXT,
                cloud_updated_at TEXT,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE transcriptions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                text TEXT NOT NULL,
                raw_text TEXT,
                has_audio INTEGER NOT NULL DEFAULT 0,
                audio_duration_ms INTEGER,
                provider TEXT,
                model TEXT,
                status TEXT NOT NULL DEFAULT 'completed',
                client_transcription_id TEXT,
                cloud_id TEXT,
                sync_status TEXT DEFAULT 'pending',
                deleted_at TEXT,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE speaker_profiles (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                display_name TEXT NOT NULL,
                email TEXT,
                embedding BLOB NOT NULL,
                sample_count INTEGER DEFAULT 1,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE note_speaker_embeddings(note_id INTEGER, speaker_id TEXT, embedding BLOB);
            CREATE TABLE speaker_mappings (
                note_id INTEGER NOT NULL,
                speaker_id TEXT NOT NULL,
                profile_id INTEGER,
                display_name TEXT NOT NULL,
                PRIMARY KEY (note_id, speaker_id)
            );
            CREATE TABLE google_calendar_tokens (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                google_email TEXT NOT NULL UNIQUE,
                access_token TEXT NOT NULL,
                refresh_token TEXT NOT NULL,
                expires_at INTEGER NOT NULL,
                scope TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE spaces (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                cloud_team_id TEXT
            );
            ",
        )
        .await
        .unwrap();

        pool.execute(
            r"
            INSERT INTO folders (id, name, cloud_id, sync_status) VALUES (1, 'Videos', 'cl_1', 'synced');
            INSERT INTO folders (id, name, deleted_at) VALUES (2, 'Removed', '2026-01-01');
            INSERT INTO notes (id, title, content, folder_id, cloud_id, share_token)
                VALUES (1, 'Kickoff', 'we agreed on the warehouse plan', 1, 'cl_n1', 'tok_public');
            INSERT INTO notes (id, title, content, folder_id, deleted_at)
                VALUES (2, 'Trashed', 'should not be imported', 1, '2026-02-02');
            INSERT INTO notes (id, title, content, folder_id)
                VALUES (3, 'Orphan', 'folder was deleted', 2);
            INSERT INTO transcriptions (id, text, provider, model) VALUES (1, 'hello there', 'openai', 'whisper-1');
            INSERT INTO transcriptions (id, text, deleted_at) VALUES (2, 'deleted dictation', '2026-03-03');
            INSERT INTO speaker_profiles (id, display_name, embedding) VALUES (1, 'Ada', X'00FF10');
            INSERT INTO note_speaker_embeddings VALUES(1, 'S1', X'00FF10');
            INSERT INTO speaker_mappings (note_id, speaker_id, profile_id, display_name)
                VALUES (1, 'S1', 1, 'Ada');
            INSERT INTO speaker_mappings (note_id, speaker_id, display_name)
                VALUES (2, 'S1', 'Belongs to a trashed note');
            INSERT INTO google_calendar_tokens (google_email, access_token, refresh_token, expires_at, scope)
                VALUES ('user@example.com', 'ya29.access', '1//refresh-secret', 1893456000, 'calendar.readonly');
            INSERT INTO spaces (name, cloud_team_id) VALUES ('Team', 'team_1');
            ",
        )
        .await
        .unwrap();

        pool
    }

    async fn run_import() -> (ImportReport, Db, MemoryCredentialStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        let creds = MemoryCredentialStore::new();
        let report = from_openwhispr(&target, &src_path, &creds).await.unwrap();
        (report, target, creds, dir)
    }

    #[tokio::test]
    async fn oversized_source_row_is_refused_without_partial_import() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("size-fixture.db");
        let fixture = openwhispr_fixture(&source).await;
        sqlx::query("INSERT INTO notes(title,content) VALUES ('oversized',zeroblob(33554433))")
            .execute(&fixture)
            .await
            .unwrap();
        fixture.close().await;
        let target = Db::open(&dir.path().join("target.db")).await.unwrap();
        let error = from_openwhispr(&target, &source, &MemoryCredentialStore::new())
            .await
            .unwrap_err();
        assert!(
            error.to_string().to_lowercase().contains("too big"),
            "{error}"
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn unsafe_source_ids_roll_back_the_import() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.db");
        let fixture = openwhispr_fixture(&source).await;
        sqlx::query("INSERT INTO notes (id,title,content) VALUES (?,?,?)")
            .bind(i64::MAX)
            .bind("fixture")
            .bind("fixture")
            .execute(&fixture)
            .await
            .unwrap();
        fixture.close().await;
        let target = Db::open(&dir.path().join("target.db")).await.unwrap();
        let creds = MemoryCredentialStore::new();
        let error = from_openwhispr(&target, &source, &creds).await.unwrap_err();
        assert!(error.to_string().contains("unsupported numeric identifier"));
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notes")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn reports_tables_left_behind_and_deleted_rows() {
        let (report, _target, _, _dir) = run_import().await;
        let left: Vec<_> = report
            .left_behind_tables
            .iter()
            .map(|t| (t.table.as_str(), t.rows))
            .collect();
        assert_eq!(left, vec![("note_speaker_embeddings", 1), ("spaces", 1)]);
        for table in ["folders", "notes", "transcriptions"] {
            let detail = report.tables.iter().find(|t| t.table == table).unwrap();
            assert_eq!(detail.deleted_left_out, 1, "{table}");
        }
        let speakers = report
            .tables
            .iter()
            .find(|t| t.table == "speaker_profiles")
            .unwrap();
        assert_eq!(speakers.deleted_left_out, 0);
    }

    #[test]
    fn sqlite_identifiers_escape_quotes_and_keep_semicolons_inside() {
        assert_eq!(
            quote_sqlite_identifier("odd\"; DROP TABLE notes;--"),
            "\"odd\"\"; DROP TABLE notes;--\""
        );
    }

    #[tokio::test]
    async fn reports_unknown_tables_safely_and_excludes_virtual_search_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let source = openwhispr_fixture(&path).await;
        source
            .execute(
                r#"
            CREATE TABLE "odd""; DROP TABLE notes;--" (value TEXT);
            INSERT INTO "odd""; DROP TABLE notes;--" VALUES ('one'), ('two');
            CREATE TABLE empty_unknown (value TEXT);
            cReAtE vIrTuAl TaBlE source_search USING fts5(content);
            INSERT INTO source_search VALUES ('derived text');
        "#,
            )
            .await
            .unwrap();
        source.close().await;
        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        let report = from_openwhispr(&target, &path, &MemoryCredentialStore::new())
            .await
            .unwrap();
        let left: Vec<_> = report
            .left_behind_tables
            .iter()
            .map(|t| (t.table.as_str(), t.rows))
            .collect();
        assert_eq!(
            left,
            vec![
                ("empty_unknown", 0),
                ("note_speaker_embeddings", 1),
                ("odd\"; DROP TABLE notes;--", 2),
                ("spaces", 1)
            ]
        );
        assert_eq!(
            report
                .tables
                .iter()
                .find(|t| t.table == "notes")
                .unwrap()
                .copied,
            1
        );
        let source = open_source_read_only(&path).await.unwrap();
        let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(&source)
            .await
            .unwrap();
        assert_eq!(notes, 3);
        // Failure to count an exotic or unreadable table is nonfatal.
        assert_eq!(count_source_table(&source, "missing table").await, 0);
        source.close().await;
    }

    /// The pair RUSTSEC-2026-0459 needs. The matching pair is the control: it is
    /// the same database, and it opens.
    #[tokio::test]
    async fn a_database_whose_wal_was_written_for_another_page_size_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true)
                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal),
            )
            .await
            .unwrap();
        sqlx::query("CREATE TABLE a (n INTEGER)")
            .execute(&writer)
            .await
            .unwrap();
        sqlx::query("PRAGMA wal_checkpoint(FULL)")
            .execute(&writer)
            .await
            .unwrap();
        sqlx::query("INSERT INTO a VALUES (1)")
            .execute(&writer)
            .await
            .unwrap();
        // Copied while open, as closing the last connection removes the WAL.
        let copy = dir.path().join("copy.db");
        let wal = dir.path().join("copy.db-wal");
        std::fs::copy(&path, &copy).unwrap();
        std::fs::copy(dir.path().join("source.db-wal"), &wal).unwrap();
        open_source_read_only(&copy).await.unwrap().close().await;

        let mut bytes = std::fs::read(&wal).unwrap();
        bytes[8..12].copy_from_slice(&8192_u32.to_be_bytes());
        std::fs::write(&wal, bytes).unwrap();
        let error = open_source_read_only(&copy).await.unwrap_err();
        assert!(
            error.to_string().contains("do not belong together"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn importing_a_held_open_wal_source_preserves_main_and_wal_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let source = openwhispr_fixture(&path).await;
        source.execute("PRAGMA journal_mode = WAL").await.unwrap();
        source
            .execute("INSERT INTO spaces (name) VALUES ('only in WAL')")
            .await
            .unwrap();
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        let wal = PathBuf::from(wal);
        let mut shm = path.as_os_str().to_owned();
        shm.push("-shm");
        assert!(PathBuf::from(shm).exists());
        let main_before = std::fs::read(&path).unwrap();
        let wal_before = std::fs::read(&wal).unwrap();
        assert!(!wal_before.is_empty());
        assert!(!String::from_utf8_lossy(&main_before).contains("only in WAL"));
        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        let report = from_openwhispr(&target, &path, &MemoryCredentialStore::new())
            .await
            .unwrap();
        assert_eq!(
            report
                .left_behind_tables
                .iter()
                .find(|t| t.table == "spaces")
                .unwrap()
                .rows,
            2
        );
        assert_eq!(main_before, std::fs::read(&path).unwrap());
        assert_eq!(wal_before, std::fs::read(&wal).unwrap());
        source.close().await;
    }

    /// What the read-only import writes to the source's `-shm` (KNEG-507): the
    /// module doc said SQLite "may update" it, which was believed, not traced.
    ///
    /// The wal-index starts with two copies of its 48-byte header and then the
    /// checkpoint information (`WalCkptInfo` in SQLite's `wal.c`, bytes
    /// 96..136): `nBackfill` at 96, the five four-byte reader marks
    /// `aReadMark` at 100..120, then lock bytes, `nBackfillAttempted` and
    /// padding. A reader takes a reader mark; a change anywhere else, those
    /// neighbours included, would be more than that. Nothing is required to
    /// change: the test bounds what may.
    #[tokio::test]
    async fn a_read_only_import_changes_only_reader_marks_in_the_sources_shm() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let source = openwhispr_fixture(&path).await;
        source.execute("PRAGMA journal_mode = WAL").await.unwrap();
        source
            .execute("PRAGMA wal_autocheckpoint = 0")
            .await
            .unwrap();
        source
            .execute("INSERT INTO spaces (name) VALUES ('only in WAL')")
            .await
            .unwrap();
        let mut shm = path.as_os_str().to_owned();
        shm.push("-shm");
        let shm = PathBuf::from(shm);
        let before = std::fs::read(&shm).unwrap();

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        from_openwhispr(&target, &path, &MemoryCredentialStore::new())
            .await
            .unwrap();

        let after = std::fs::read(&shm).unwrap();
        assert_eq!(before.len(), after.len(), "the index did not grow");
        let changed: Vec<usize> = before
            .iter()
            .zip(&after)
            .enumerate()
            .filter_map(|(i, (a, b))| (a != b).then_some(i))
            .collect();
        assert!(
            changed.iter().all(|i| (100..120).contains(i)),
            "bytes changed outside the reader marks: {changed:?}"
        );
        source.close().await;
    }

    #[tokio::test]
    async fn copies_the_rows_that_were_not_soft_deleted() {
        let (report, target, _, _dir) = run_import().await;

        let folders: i64 = sqlx::query_scalar("SELECT count(*) FROM folders")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(folders, 1, "the soft-deleted folder must not be imported");

        let titles: Vec<String> = sqlx::query_scalar("SELECT title FROM notes ORDER BY id")
            .fetch_all(target.pool())
            .await
            .unwrap();
        assert_eq!(
            titles,
            vec!["Kickoff".to_owned()],
            "only the live note survives"
        );

        let texts: Vec<String> = sqlx::query_scalar("SELECT text FROM transcriptions")
            .fetch_all(target.pool())
            .await
            .unwrap();
        assert_eq!(texts, vec!["hello there".to_owned()]);

        // Exact counts, so a regression that quietly stops copying a table is a
        // failure rather than a still-passing inequality.
        let copied: Vec<(&str, u64)> = report
            .tables
            .iter()
            .filter(|t| t.copied > 0)
            .map(|t| (t.table.as_str(), t.copied))
            .collect();
        assert_eq!(
            copied,
            vec![
                ("folders", 1),
                ("notes", 1),
                ("transcriptions", 1),
                ("speaker_profiles", 1),
                ("speaker_mappings", 1),
            ]
        );
    }

    #[tokio::test]
    async fn a_row_whose_parent_was_dropped_is_skipped_and_counted() {
        let (report, _target, _, _dir) = run_import().await;

        // note 3 pointed at folder 2, which was soft-deleted; speaker_mappings
        // row for note 2 pointed at a soft-deleted note.
        let skipped: u64 = report.total_skipped();
        assert!(
            skipped >= 2,
            "expected the orphans to be skipped, got {skipped}"
        );

        let notes = report.tables.iter().find(|t| t.table == "notes").unwrap();
        assert_eq!(notes.copied, 1);
        assert_eq!(notes.skipped, 1, "the note whose folder was deleted");
    }

    #[tokio::test]
    async fn cloud_and_sync_columns_are_reported_as_dropped_and_do_not_arrive() {
        let (report, target, _, _dir) = run_import().await;

        let dropped = dropped_by_table(&report);
        let note_drops = dropped.get("notes").unwrap();
        for expected in [
            "cloud_id",
            "client_note_id",
            "sync_status",
            "share_token",
            "space_id",
        ] {
            assert!(
                note_drops.contains(&expected.to_owned()),
                "{expected} should be reported dropped"
            );
        }

        // And the target has no such column to receive them.
        crate::assert_no_credential_columns(target.pool())
            .await
            .unwrap();
        let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('notes')")
            .fetch_all(target.pool())
            .await
            .unwrap();
        assert!(!cols.iter().any(|c| c == "share_token"));
    }

    #[tokio::test]
    async fn the_spaces_table_is_left_behind_entirely() {
        let (report, target, _, _dir) = run_import().await;
        assert!(!report.tables.iter().any(|t| t.table == "spaces"));

        let exists: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name = 'spaces'")
                .fetch_one(target.pool())
                .await
                .unwrap();
        assert_eq!(exists, 0);
    }

    #[tokio::test]
    async fn oauth_tokens_move_to_the_credential_store_and_sqlite_keeps_only_a_reference() {
        let (report, target, creds, _dir) = run_import().await;

        assert_eq!(report.relocated_credentials.len(), 1);
        let moved = &report.relocated_credentials[0];
        assert_eq!(moved.account, "user@example.com");
        assert_eq!(moved.slot, "calendar-google-1");

        // The secret is in the credential store...
        let slot = KeyRef::new(&moved.slot).unwrap();
        let stored = creds.get(&slot).unwrap();
        assert!(stored.expose().contains("1//refresh-secret"));

        // ...and the database has the slot name, not the token.
        let token_ref: String = sqlx::query_scalar("SELECT token_ref FROM google_calendar_tokens")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(token_ref, "calendar-google-1");
    }

    /// Every file the database is made of, as one searchable string.
    ///
    /// **SQLite in WAL mode is three files, and a committed row can be in any
    /// of them.** Reading only `kw.db` is how the assertion below came to pass
    /// for the wrong reason: on two runs in four hundred under load, the
    /// checkpoint `Db::close` relies on had not landed by the time the file was
    /// read, so the main file held neither the token nor the slot. Both "must
    /// not appear" assertions passed against a file with nothing in it, and the
    /// only thing that noticed was the positive control (KNEG-88).
    ///
    /// Reading all three is the fix and the stronger claim at once: a refresh
    /// token sitting in `kw.db-wal` is exactly as leaked as one in `kw.db`, and
    /// the old test would not have seen it.
    ///
    /// Built from the `OsStr` rather than from `display()`, which is lossy and
    /// would look for the wrong file under a path that does not survive it.
    fn every_database_file(path: &Path) -> String {
        let mut text = String::new();
        for suffix in ["", "-wal", "-shm"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            if let Ok(bytes) = std::fs::read(PathBuf::from(name)) {
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        text
    }

    /// Reading only the main file is not enough, and this does not wait for luck
    /// to prove it.
    ///
    /// The real intermittent failure needed a loaded machine and appeared twice
    /// in four hundred runs — which is a poor thing to hang a regression test on.
    /// Holding the database open forces exactly the same state every time:
    /// nothing has closed, so nothing has checkpointed, and a committed row is
    /// in `-wal` and not in `kw.db`.
    ///
    /// The first assertion is the premise, not decoration. If SQLite ever
    /// checkpoints eagerly enough to put the row in the main file, this test
    /// stops testing anything — and it should say so rather than pass.
    #[tokio::test]
    async fn a_row_that_is_only_in_the_wal_is_still_found() {
        const MARKER: &str = "a-marker-no-schema-would-contain";

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kw.db");
        let db = Db::open(&path).await.unwrap();
        crate::settings::set(db.pool(), "meetings.language", &MARKER)
            .await
            .unwrap();

        let main_only = std::fs::read(&path).unwrap();
        assert!(
            !String::from_utf8_lossy(&main_only).contains(MARKER),
            "premise failed: an open WAL database checkpointed on its own, so this test is no \
             longer exercising the case it was written for"
        );

        assert!(
            every_database_file(&path).contains(MARKER),
            "a committed row was missed because it was still in the write-ahead log"
        );

        db.close().await;
    }

    #[tokio::test]
    async fn no_plaintext_token_appears_anywhere_in_the_target_file() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let target_path = dir.path().join("kw.db");
        let target = Db::open(&target_path).await.unwrap();
        let creds = MemoryCredentialStore::new();
        from_openwhispr(&target, &src_path, &creds).await.unwrap();
        target.close().await;

        // The strongest form of the assertion: grep the bytes on disk -- all of
        // them. See `every_database_file` for why "all of them" is load-bearing
        // rather than thorough.
        let haystack = every_database_file(&target_path);
        assert!(
            !haystack.contains("1//refresh-secret"),
            "refresh token reached the database file"
        );
        assert!(
            !haystack.contains("ya29.access"),
            "access token reached the database file"
        );
        // The control, and it earns its place: without it the two assertions
        // above would certify a file that contains nothing at all. It is the
        // assertion that actually fired, twice in four hundred runs, and it is
        // how this was found.
        assert!(
            haystack.contains("calendar-google-1"),
            "the slot reference should be there, so the two assertions above were reading \
             a database whose contents had not landed yet"
        );
    }

    #[tokio::test]
    async fn the_source_database_is_not_modified() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let before = std::fs::read(&src_path).unwrap();

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        from_openwhispr(&target, &src_path, &MemoryCredentialStore::new())
            .await
            .unwrap();

        let after = std::fs::read(&src_path).unwrap();
        assert_eq!(
            before, after,
            "the import must not write to the source file"
        );
    }

    #[tokio::test]
    async fn fts_is_populated_by_the_triggers_during_import() {
        let (report, target, _, _dir) = run_import().await;
        assert_eq!(report.fts_rows, 1);

        let hits: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                .bind("warehouse")
                .fetch_one(target.pool())
                .await
                .unwrap();
        assert_eq!(
            hits, 1,
            "an imported note should be searchable without a manual rebuild"
        );
    }

    #[tokio::test]
    async fn an_imported_note_says_nothing_about_where_it_was_transcribed() {
        // KNEG-368. OpenWhispr never recorded it, and `COPY_PLAN` names the
        // columns copied, so an imported note is one from before the record.
        let (_report, target, _, _dir) = run_import().await;
        let recorded: Vec<Option<String>> = sqlx::query_scalar("SELECT transcribed_by FROM notes")
            .fetch_all(target.pool())
            .await
            .unwrap();
        assert_eq!(recorded, vec![None], "the one live note, unattributed");
    }

    #[tokio::test]
    async fn blobs_survive_the_copy() {
        let (_report, target, _, _dir) = run_import().await;
        let embedding: Vec<u8> = sqlx::query_scalar("SELECT embedding FROM speaker_profiles")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(embedding, vec![0x00, 0xFF, 0x10]);
        let cached: i64 = sqlx::query_scalar("SELECT count(*) FROM note_speaker_embeddings")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(
            cached, 0,
            "Import must never restore per-meeting voice caches"
        );
    }

    #[tokio::test]
    async fn importing_into_a_database_that_already_has_data_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        sqlx::query("INSERT INTO folders (name) VALUES ('Mine')")
            .execute(target.pool())
            .await
            .unwrap();

        let err = from_openwhispr(&target, &src_path, &MemoryCredentialStore::new())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already has"), "got {err}");
    }

    /// KNEG-401. A note in Trash is still a row whose id an import would
    /// collide with, so it counts, and the refusal says where those notes are.
    #[tokio::test]
    async fn notes_in_trash_count_and_the_refusal_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        sqlx::query("INSERT INTO notes (title, trashed_at) VALUES ('Deleted', CURRENT_TIMESTAMP)")
            .execute(target.pool())
            .await
            .unwrap();

        let err = from_openwhispr(&target, &src_path, &MemoryCredentialStore::new())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("already has 1 row(s) in notes, 1 of them in Trash"),
            "got {err}"
        );
        assert!(err.contains("until the Trash is emptied"), "got {err}");
    }

    #[tokio::test]
    async fn a_source_missing_optional_tables_and_columns_still_imports() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("old.db");

        // An install from before half the ALTERs ran: notes has no
        // enhanced_content, and there are no calendar or speaker tables at all.
        let options = SqliteConnectOptions::new()
            .filename(&src_path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        pool.execute(
            r"
            CREATE TABLE notes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                content TEXT NOT NULL DEFAULT ''
            );
            INSERT INTO notes (title, content) VALUES ('Early note', 'from an old install');
            ",
        )
        .await
        .unwrap();
        pool.close().await;

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        let report = from_openwhispr(&target, &src_path, &MemoryCredentialStore::new())
            .await
            .unwrap();

        assert_eq!(report.total_copied(), 1);
        assert!(report.absent_tables.contains(&"folders".to_owned()));
        assert!(report
            .absent_tables
            .contains(&"google_calendars".to_owned()));

        let notes = report.tables.iter().find(|t| t.table == "notes").unwrap();
        assert!(notes
            .absent_columns
            .contains(&"enhanced_content".to_owned()));
        assert_eq!(notes.copied, 1);
    }

    #[tokio::test]
    async fn a_skipped_row_reports_why_it_was_skipped() {
        let (report, _target, _, _dir) = run_import().await;

        let notes = report.tables.iter().find(|t| t.table == "notes").unwrap();
        assert_eq!(notes.skipped, 1);
        let reason = notes.skip_reason.as_deref().unwrap_or_default();
        assert!(
            reason.to_lowercase().contains("foreign key"),
            "a skip count with no reason is not actionable; got {reason:?}"
        );

        // A table that lost nothing must not invent a reason.
        let transcriptions = report
            .tables
            .iter()
            .find(|t| t.table == "transcriptions")
            .unwrap();
        assert_eq!(transcriptions.skipped, 0);
        assert_eq!(transcriptions.skip_reason, None);
    }

    #[tokio::test]
    async fn nothing_is_written_when_the_target_is_rejected() {
        // The emptiness check runs before the transaction opens, so a refused
        // import must not have touched the credential store either.
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("transcriptions.db");
        openwhispr_fixture(&src_path).await.close().await;

        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        sqlx::query("INSERT INTO notes (title) VALUES ('mine')")
            .execute(target.pool())
            .await
            .unwrap();

        let creds = MemoryCredentialStore::new();
        assert!(from_openwhispr(&target, &src_path, &creds).await.is_err());

        assert!(
            !creds.contains(&KeyRef::new("calendar-google-1").unwrap()),
            "a refused import must not have stored a credential"
        );
        let folders: i64 = sqlx::query_scalar("SELECT count(*) FROM folders")
            .fetch_one(target.pool())
            .await
            .unwrap();
        assert_eq!(folders, 0, "no rows should have been copied");
    }

    #[tokio::test]
    async fn a_missing_source_file_is_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let target = Db::open(&dir.path().join("kw.db")).await.unwrap();
        let err = from_openwhispr(
            &target,
            &dir.path().join("nope.db"),
            &MemoryCredentialStore::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("no database at"));
    }

    /// `MUST_BE_EMPTY` is exactly the autoincrement half of `COPY_PLAN`, in
    /// both directions.
    ///
    /// The rule is stated on `MUST_BE_EMPTY` and held exactly when this was
    /// written, having been written down nowhere for the whole life of the
    /// importer. It is checked against the *live schema* rather than a second
    /// hand-written list, because a test that restates the nine names proves
    /// only that somebody typed them twice.
    ///
    /// Mutation that turns it red: add an `INTEGER PRIMARY KEY AUTOINCREMENT`
    /// table to `COPY_PLAN` and leave it out of `MUST_BE_EMPTY`, or add
    /// `contacts` -- keyed by `email` -- to `MUST_BE_EMPTY`.
    #[tokio::test]
    async fn must_be_empty_is_exactly_the_autoincrement_tables() {
        let db = Db::open_in_memory().await.unwrap();

        let mut autoincrement = 0_usize;
        let mut natural_key = 0_usize;

        for (table, _) in COPY_PLAN {
            let sql: Option<String> = sqlx::query_scalar(
                "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_optional(db.pool())
            .await
            .unwrap();

            // The control. Without it a table renamed in the migration and not
            // here yields `None`, every comparison below reads it as "not
            // autoincrement", and the test passes having measured nothing.
            let sql =
                sql.unwrap_or_else(|| panic!("{table} is in COPY_PLAN but not in the schema"));
            assert!(
                sql.contains("CREATE TABLE"),
                "{table}: schema row is not a table definition: {sql}"
            );

            let ids_are_ours = sql.contains("AUTOINCREMENT");
            if ids_are_ours {
                autoincrement = autoincrement.saturating_add(1);
            } else {
                natural_key = natural_key.saturating_add(1);
            }

            assert_eq!(
                ids_are_ours,
                MUST_BE_EMPTY.contains(table),
                "{table}: autoincrement is {ids_are_ours} but MUST_BE_EMPTY membership is {}. \
                 Every COPY_PLAN table whose ids SQLite hands out has to be refused when the \
                 target already holds rows, and no other table has an id to collide.",
                MUST_BE_EMPTY.contains(table)
            );
        }

        // The other direction, which also covers the two token tables that are
        // in MUST_BE_EMPTY and deliberately not in COPY_PLAN.
        for table in MUST_BE_EMPTY {
            let sql: Option<String> = sqlx::query_scalar(
                "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_optional(db.pool())
            .await
            .unwrap();
            let sql =
                sql.unwrap_or_else(|| panic!("{table} is in MUST_BE_EMPTY but not in the schema"));
            assert!(
                sql.contains("AUTOINCREMENT"),
                "{table} is refused when non-empty, but its ids are not SQLite's to collide: {sql}"
            );
        }

        // Vacuity control: both buckets are populated, so the equivalence above
        // cannot have been satisfied by every table falling on one side of it.
        assert!(autoincrement > 0, "no autoincrement table was examined");
        assert!(natural_key > 0, "no natural-key table was examined");
    }
}
