//! KNEG-710, KNEG-711: what is deleted for good is in no file afterwards,
//! while the application still runs.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use kw_notes_core::{known_voices, notes, recordings, trash};
use kw_storage::Db;

fn holding(dir: &Path, word: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .filter(|path| {
            std::fs::read(path)
                .unwrap()
                .to_ascii_lowercase()
                .windows(word.len())
                .any(|window| window == word.as_bytes())
        })
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[tokio::test]
async fn a_note_deleted_forever_and_a_forgotten_voice_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let recordings_dir = dir.path().join("meetings");
    std::fs::create_dir(&recordings_dir).unwrap();
    let db = Db::open(&dir.path().join("notes.db")).await.unwrap();
    let copy = dir.path().join("notes.db.pre-upgrade-v28-abc.sqlite");
    let insert = |title: &'static str| {
        sqlx::query_scalar::<_, i64>(
            "INSERT INTO notes(title,content,transcript) VALUES (?1,?1,json_array(json_object('text',?1))) RETURNING id",
        )
        .bind(title)
        .fetch_one(db.pool())
    };
    let deleted = insert("zebrafish").await.unwrap();
    insert("keepsake").await.unwrap();
    std::fs::write(&copy, b"an older zebrafish").unwrap();

    // In Trash it can still come back, so nothing is erased yet.
    assert!(trash::trash(db.pool(), deleted).await.unwrap());
    assert!(copy.exists() && !holding(dir.path(), "zebrafish").is_empty());
    assert!(
        recordings::delete_forever(db.pool(), deleted, &recordings_dir)
            .await
            .unwrap()
    );
    assert_eq!(holding(dir.path(), "zebrafish"), Vec::<String>::new());
    assert_eq!(
        notes::search(db.pool(), "keepsake", 10)
            .await
            .unwrap()
            .len(),
        1
    );

    let voice: i64 = sqlx::query_scalar(
        "INSERT INTO speaker_profiles(display_name,embedding) VALUES ('Quagmire',x'00') RETURNING id",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    std::fs::write(&copy, b"an older quagmire").unwrap();
    known_voices::delete(db.pool(), voice).await.unwrap();
    assert_eq!(holding(dir.path(), "quagmire"), Vec::<String>::new());
    db.close().await;
}
