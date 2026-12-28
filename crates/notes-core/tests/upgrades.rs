//! File-backed upgrades. Historical schemas use the same SQL bytes and SQLx
//! ledger as the app. No database or recording is copied from a user profile.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use kw_notes_core::{
    notes,
    recordings::{
        self,
        ownership::{self, Owner},
    },
    speaker_labels, speakers, summary, trash,
};
use kw_storage::{jobs, settings, Db};
use sqlx::{migrate::Migrator, sqlite::SqliteConnectOptions, SqlitePool};
use std::path::Path;

static SCHEMAS: Migrator = sqlx::migrate!("../storage/migrations");
const WORDS: &str = r#"[{"text":"Projektåterblick","start":0.0,"end":0.1}]"#;
const WAV: &str = "synthetic.wav";

fn synthesize(path: &Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(path, spec).unwrap();
    for index in 0..1600i16 {
        wav.write_sample(index).unwrap();
    }
    wav.finalize().unwrap();
}

async fn connect(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .unwrap()
}

/// Seed only features present at this starting version. An empty install takes
/// the production path without any setup connection.
async fn historical(path: &Path, version: i64) {
    let pool = connect(path).await;
    Migrator {
        migrations: SCHEMAS
            .iter()
            .filter(|m| m.version <= version)
            .cloned()
            .collect::<Vec<_>>()
            .into(),
        ..Migrator::DEFAULT
    }
    .run(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO settings (key, value) VALUES ('processing.localOnly','true');
        INSERT INTO folders(id,name) VALUES (91,'Fiktivt projekt');
        INSERT INTO transcriptions(id,text) VALUES (301,'Innerröst');
        INSERT INTO notes(id,title,content,note_type,folder_id,enhanced_content)
        VALUES (201,'Testmöte','En privat anteckning','meeting',91,'Beslutsunderlag');",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE notes SET transcript=? WHERE id=201")
        .bind(WORDS)
        .execute(&pool)
        .await
        .unwrap();
    if version >= 2 {
        synthesize(&path.with_file_name(WAV));
        sqlx::query(
            "INSERT INTO note_recordings(note_id,storage_key,duration_seconds) VALUES(201,?,0.1)",
        )
        .bind(WAV)
        .execute(&pool)
        .await
        .unwrap();
    }
    if version >= 3 {
        sqlx::query("INSERT INTO import_jobs(id,stage) VALUES ('incomplete','transcribing')")
            .execute(&pool)
            .await
            .unwrap();
    }
    if version >= 5 {
        sqlx::query("INSERT INTO note_summary_meta(note_id,revision,edited,source_transcript) VALUES(201,4,1,?)")
            .bind(WORDS).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,expected_revision)
            VALUES(201,'processing','{}',?,4)").bind(WORDS).execute(&pool).await.unwrap();
    }
    if version >= 11 {
        sqlx::query(
            "INSERT INTO notes(id,folder_id,title,content,trashed_at)
            VALUES(202,91,'Raderad','Papperskorgsord','2026-01-03 04:05:06')",
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    if version >= 15 {
        sqlx::query("INSERT INTO note_speaker_jobs(note_id,status) VALUES(201,'processing')")
            .execute(&pool)
            .await
            .unwrap();
    }
    if version >= 20 {
        synthesize(&path.with_file_name("pending.wav"));
        sqlx::raw_sql("INSERT INTO notes(id,title,content,note_type) VALUES(203,'Avbrutet','Sparad text','meeting');
            INSERT INTO meeting_provisional_notes(storage_key,note_id) VALUES('pending.wav',203);")
            .execute(&pool).await.unwrap();
    }
    if version >= 27 {
        kw_storage::activity::begin_download(&pool, "speech", "test-model", "test-attempt")
            .await
            .unwrap();
    }
    if version >= 28 {
        sqlx::query("INSERT INTO note_recognition_jobs(note_id,operation,storage_key,model,language,delete_after,stage)
                 SELECT note_id,'test-recognition',storage_key,'base','sv',0,'processing' FROM note_recordings LIMIT 1")
            .execute(&pool).await.unwrap();
    }
    pool.close().await;
}

async fn verify(path: &Path, version: i64, already_recovered: bool) {
    let db = Db::open(path).await.unwrap();
    let pool = db.pool();
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success=1 ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        versions,
        SCHEMAS.iter().map(|m| m.version).collect::<Vec<_>>()
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(pool)
            .await
            .unwrap(),
        "ok"
    );
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .unwrap()
        .is_empty());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(
        count,
        i64::from(version > 0) + i64::from(version >= 11) + i64::from(version >= 20)
    );
    if version == 0 {
        db.close().await;
        return;
    }
    assert_eq!(
        settings::get_strict::<bool>(pool, "processing.localOnly")
            .await
            .unwrap(),
        Some(true)
    );
    let note = notes::get(pool, 201).await.unwrap().unwrap();
    assert_eq!(note.folder_id, Some(91));
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM folders WHERE id=91")
            .fetch_one(pool)
            .await
            .unwrap(),
        "Fiktivt projekt"
    );
    assert_eq!(note.content, "En privat anteckning");
    assert_eq!(note.enhanced_content.as_deref(), Some("Beslutsunderlag"));
    assert_eq!(note.transcript.as_deref(), Some(WORDS));
    for term in ["anteckning", "Beslutsunderlag", "Projektåterblick"] {
        let hits = notes::search(pool, term, 10).await.unwrap();
        assert_eq!(hits.len(), 1, "from {version}, query {term}");
        let hit = hits.first().unwrap();
        assert_eq!(hit.id, 201);
        if term == "Projektåterblick" {
            assert_eq!(hit.transcript_row.as_ref().map(|r| r.index), Some(0));
        }
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT rowid FROM transcriptions_fts WHERE transcriptions_fts MATCH 'Innerröst'"
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        301
    );
    let owners = ownership::snapshot(pool).await.unwrap();
    if version >= 2 {
        assert_eq!(owners.get(WAV), Some(&Owner::Attached(201)));
        let key = recordings::playable_key(pool, 201).await.unwrap().unwrap();
        let file = recordings::resolve(path.parent().unwrap(), &key).unwrap();
        let audio = hound::WavReader::open(file).unwrap();
        assert_eq!(audio.spec().sample_rate, 16000);
        assert!(audio
            .into_samples::<i16>()
            .map(Result::unwrap)
            .eq(0i16..1600));
    }
    if version >= 11 {
        assert!(trash::is_trashed(pool, 202).await.unwrap());
        assert!(notes::search(pool, "Papperskorgsord", 10)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT content FROM notes WHERE id=202")
                .fetch_one(pool)
                .await
                .unwrap(),
            "Papperskorgsord"
        );
    }
    if version >= 20 {
        assert_eq!(owners.get("pending.wav"), Some(&Owner::Pending(203)));
        assert!(path.with_file_name("pending.wav").is_file());
    }
    verify_jobs(pool, version, already_recovered).await;
    kw_notes_core::correction::interrupt(pool).await.unwrap();
    kw_storage::activity::interrupt_downloads(pool)
        .await
        .unwrap();
    jobs::interrupt_unfinished(pool).await.unwrap();
    speaker_labels::recover(pool).await.unwrap();
    summary::recover(pool).await.unwrap();
    verify_jobs(pool, version, true).await;
    db.close().await;
}

async fn verify_jobs(pool: &SqlitePool, version: i64, recovered: bool) {
    let pending = if recovered {
        "interrupted"
    } else {
        "processing"
    };
    if version >= 28 {
        let stage: String = sqlx::query_scalar(
            "SELECT stage FROM note_recognition_jobs WHERE operation='test-recognition'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            stage,
            if recovered {
                "interrupted"
            } else {
                "processing"
            }
        );
    }
    if version >= 27 {
        let stage: String = sqlx::query_scalar(
            "SELECT stage FROM activity_downloads WHERE operation_id='test-attempt'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(stage, if recovered { "interrupted" } else { "running" });
    }
    if version >= 3 {
        let job = jobs::get(pool, "incomplete").await.unwrap().unwrap();
        assert_eq!(job.stage, if recovered { "failed" } else { "transcribing" });
        assert_eq!(
            job.error.as_deref(),
            recovered.then_some(jobs::INTERRUPTED_ERROR)
        );
    }
    if version >= 5 {
        let (revision, edited, status, expected, source): (i64, bool, String, i64, String) =
            sqlx::query_as(
                "SELECT revision,edited,j.status,j.expected_revision,j.source_transcript
             FROM note_summary_meta m JOIN note_summary_jobs j USING(note_id) WHERE note_id=201",
            )
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(
            (revision, edited, status.as_str(), expected, source.as_str()),
            (4, true, pending, 4, WORDS)
        );
    }
    if version >= 15 {
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "SELECT status FROM note_speaker_jobs WHERE note_id=201"
            )
            .fetch_one(pool)
            .await
            .unwrap(),
            pending
        );
    }
}

#[tokio::test]
async fn clean_and_every_shipped_schema_upgrade_through_production_open() {
    let latest = SCHEMAS.iter().next_back().unwrap().version;
    let mut coverage = format!("### Database upgrades to {latest:04}\n\n| Starting schema | Reopened twice |\n| --- | --- |\n");
    for version in std::iter::once(0).chain(SCHEMAS.iter().map(|m| m.version)) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        eprintln!("checking synthetic profile at schema {version:04}");
        if version != 0 {
            historical(&path, version).await;
        }
        verify(&path, version, false).await;
        verify(&path, version, true).await;
        let label = if version == 0 {
            "Clean".to_owned()
        } else {
            format!("{version:04}")
        };
        coverage.push_str(&format!("| {label} | Passed |\n"));
    }
    if let Some(report) = std::env::var_os("KW_UPGRADE_REPORT") {
        std::fs::write(report, coverage).unwrap();
    }
}

#[tokio::test]
async fn an_interrupted_migration_is_rolled_back_and_reopens_on_retry() {
    // Fault the SQLx ledger write after the DDL and data backfill. This tests
    // real migration transaction boundaries, without changing a migration.
    for (before, table, column) in [
        (5, "notes", "recording_details"),
        (10, "notes", "trashed_at"),
        (22, "note_summary_jobs", "source_speakers"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("historical.db");
        let copy = root.path().join("copy.db");
        historical(&original, before).await;
        std::fs::copy(&original, &copy).unwrap();
        let pool = connect(&copy).await;
        sqlx::query(&format!(
            "CREATE TRIGGER interrupt_upgrade BEFORE INSERT ON _sqlx_migrations
               WHEN NEW.version={} BEGIN SELECT RAISE(ABORT,'fixture interrupted upgrade'); END",
            before + 1
        ))
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
        let failure = Db::open(&copy)
            .await
            .expect_err("migration must be interrupted");
        assert!(
            failure.to_string().contains("fixture interrupted upgrade"),
            "{failure}"
        );
        let pool = connect(&copy).await;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await
                .unwrap(),
            before
        );
        assert!(
            sqlx::query("SELECT 1 FROM pragma_table_info(?) WHERE name=?")
                .bind(table)
                .bind(column)
                .fetch_optional(&pool)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT content FROM notes WHERE id=201")
                .fetch_one(&pool)
                .await
                .unwrap(),
            "En privat anteckning"
        );
        sqlx::query("DROP TRIGGER interrupt_upgrade")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        verify(&copy, before, false).await;
        verify(&copy, before, true).await;
    }
}

#[tokio::test]
async fn autosaves_keep_transcript_hits_and_replace_only_changed_text() {
    let db = Db::open_in_memory().await.unwrap();
    let pool = db.pool();
    sqlx::query("INSERT INTO notes(id,title,content,note_type,transcript) VALUES(1,'Header','early','meeting',?)")
        .bind(WORDS).execute(pool).await.unwrap();
    for change in [
        "content='later'",
        "enhanced_content='recap'",
        "title='revised'",
        "folder_id=NULL",
    ] {
        sqlx::query(&format!("UPDATE notes SET {change} WHERE id=1"))
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            notes::search(pool, "Projektåterblick", 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    assert!(notes::search(pool, "early", 1).await.unwrap().is_empty());
    assert_eq!(notes::search(pool, "later", 1).await.unwrap().len(), 1);
    sqlx::query("UPDATE notes SET title='final',transcript=NULL WHERE id=1")
        .execute(pool)
        .await
        .unwrap();
    assert!(notes::search(pool, "Projektåterblick", 1)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(notes::search(pool, "final", 1).await.unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "explicit synthetic timing comparison, no machine-dependent assertion"]
async fn long_transcript_timings() {
    let segments = (0..1800)
        .map(|i| {
            serde_json::json!({
                "timestamp": i * 2,
                "text": "meeting discussion example words and minutes",
                "speaker": format!("speaker_{}", i % 4)
            })
        })
        .collect::<Vec<_>>();
    let transcript = serde_json::to_string(&segments).unwrap();
    for version in 28..=31 {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bench.db");
        historical(&path, version).await;
        let pool = connect(&path).await;
        sqlx::query("UPDATE notes SET transcript=? WHERE id=201")
            .bind(&transcript)
            .execute(&pool)
            .await
            .unwrap();
        for action in ["autosave", "search", "name"] {
            let mut samples = Vec::new();
            for i in 0..15 {
                let started = std::time::Instant::now();
                if action == "autosave" {
                    sqlx::query("UPDATE notes SET content=? WHERE id=201")
                        .bind(format!("typed {i}"))
                        .execute(&pool)
                        .await
                        .unwrap();
                } else if action == "search" {
                    assert_eq!(
                        notes::search(&pool, "discussion", 200).await.unwrap().len(),
                        1
                    );
                } else {
                    let name = format!("Person {i}");
                    assert!(speakers::rename(&pool, 201, "speaker_0", &name)
                        .await
                        .unwrap());
                }
                samples.push(started.elapsed().as_micros());
            }
            samples.sort_unstable();
            eprintln!("schema={version} {action} median_us={:?}", samples.get(7));
        }
        pool.close().await;
    }
}
