#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;

const MODEL: &str = "bge-m3-q8_0";

async fn db() -> kw_storage::Db {
    kw_storage::Db::open_in_memory().await.unwrap()
}

async fn note(pool: &SqlitePool, title: &str, rows: &[&str]) -> i64 {
    let transcript: Vec<serde_json::Value> = rows
        .iter()
        .enumerate()
        .map(|(i, text)| serde_json::json!({ "start": i as f64 * 5.0, "end": i as f64 * 5.0 + 4.0, "text": text }))
        .collect();
    sqlx::query_scalar(
        "INSERT INTO notes(title, note_type, transcript) VALUES (?, 'meeting', ?) RETURNING id",
    )
    .bind(title)
    .bind(serde_json::to_string(&transcript).unwrap())
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A stand-in embedding: one axis per word it knows, so closeness is countable.
fn embed(text: &str) -> Vec<f32> {
    let words = [
        "release",
        "thursday",
        "budget",
        "approved",
        "coffee",
        "installer",
    ];
    let lower = text.to_lowercase();
    words
        .iter()
        .map(|w| if lower.contains(w) { 1.0 } else { 0.0 })
        .chain([0.1])
        .collect()
}

fn embedded(rows: Vec<PendingRow>) -> Vec<(PendingRow, Vec<f32>)> {
    rows.into_iter()
        .map(|row| {
            let v = embed(&row.text);
            (row, v)
        })
        .collect()
}

async fn index_all(pool: &SqlitePool) {
    let at = generation(pool).await.unwrap();
    let rows = pending(pool, MODEL, 1000).await.unwrap();
    let made: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let v = embed(&row.text);
            (row, v)
        })
        .collect();
    store(pool, MODEL, at, &made).await.unwrap();
}

#[test]
fn vectors_round_trip_and_cosine_is_sound() {
    let v = vec![0.5_f32, -1.25, 3.0];
    assert_eq!(decode(&encode(&v)).unwrap(), v);
    assert!(decode(&[1, 2, 3]).is_none());
    assert!((cosine(&v, &v).unwrap() - 1.0).abs() < 1e-6);
    assert!((cosine(&[1.0, 0.0], &[0.0, 1.0]).unwrap()).abs() < 1e-6);
    assert!(cosine(&[1.0], &[1.0, 2.0]).is_none());
    assert!(cosine(&[0.0, 0.0], &[1.0, 1.0]).is_none());
}

#[tokio::test]
async fn rows_are_pending_until_embedded_and_again_when_their_text_changes() {
    let db = db().await;
    let p = db.pool();
    let id = note(
        p,
        "Weekly",
        &[
            "Release moves to Thursday.",
            "  ",
            "The budget is approved.",
        ],
    )
    .await;
    let first = pending(p, MODEL, 10).await.unwrap();
    assert_eq!(
        first.iter().map(|r| r.row_index).collect::<Vec<_>>(),
        vec![0, 2],
        "a blank row is not text"
    );
    assert_eq!(
        counts(p, MODEL).await.unwrap(),
        IndexCounts {
            indexed: 0,
            total: 2
        }
    );

    index_all(p).await;
    assert!(pending(p, MODEL, 10).await.unwrap().is_empty());
    assert_eq!(
        counts(p, MODEL).await.unwrap(),
        IndexCounts {
            indexed: 2,
            total: 2
        }
    );

    let edited = serde_json::json!([{ "start": 0.0, "text": "Release moves to Friday." }, { "text": "" }, { "start": 10.0, "text": "The budget is approved." }]);
    sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
        .bind(edited.to_string())
        .bind(id)
        .execute(p)
        .await
        .unwrap();
    let again = pending(p, MODEL, 10).await.unwrap();
    assert_eq!(
        again.iter().map(|r| r.row_index).collect::<Vec<_>>(),
        vec![0]
    );
    assert_eq!(
        counts(p, MODEL).await.unwrap(),
        IndexCounts {
            indexed: 1,
            total: 2
        }
    );
}

#[tokio::test]
async fn the_index_keeps_no_copy_of_the_words() {
    let db = db().await;
    let p = db.pool();
    note(p, "Weekly", &["A sentence nobody else said."]).await;
    index_all(p).await;
    let stored: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT text_hash, vector FROM note_row_vectors")
            .fetch_all(p)
            .await
            .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].0, text_hash("A sentence nobody else said."));
    assert!(!String::from_utf8_lossy(&stored[0].1).contains("sentence"));
}

#[tokio::test]
async fn search_ranks_by_meaning_skips_trash_and_stale_rows_and_caps_one_note() {
    let db = db().await;
    let p = db.pool();
    let weekly = note(
        p,
        "Weekly",
        &[
            "Release moves to Thursday.",
            "The release notes are late.",
            "Release day is fixed.",
            "Coffee machine broke.",
        ],
    )
    .await;
    let budget = note(p, "Budget", &["The budget is approved."]).await;
    let trashed = note(p, "Old", &["Release planning from last year."]).await;
    index_all(p).await;
    sqlx::query("UPDATE notes SET trashed_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(trashed)
        .execute(p)
        .await
        .unwrap();

    let hits = search(p, MODEL, &embed("when is the release"), 5, 0.3)
        .await
        .unwrap();
    assert!(
        hits.iter().all(|h| h.note_id != trashed),
        "a note in Trash is not found"
    );
    assert_eq!(
        hits.iter().filter(|h| h.note_id == weekly).count(),
        2,
        "at most two rows from one note"
    );
    assert!(
        hits.iter().all(|h| h.note_id != budget),
        "below the floor is not a hit"
    );
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    assert_eq!(hits[0].title, "Weekly");
    assert_eq!(hits[0].start_seconds, Some(hits[0].row_index as f64 * 5.0));

    // Changed after it was embedded: its vector no longer speaks for it.
    let edited = serde_json::json!([{ "text": "Coffee only." }]);
    sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
        .bind(edited.to_string())
        .bind(weekly)
        .execute(p)
        .await
        .unwrap();
    let hits = search(p, MODEL, &embed("when is the release"), 5, 0.3)
        .await
        .unwrap();
    assert!(hits.iter().all(|h| h.note_id != weekly));
}

#[tokio::test]
async fn prune_removes_other_models_trash_and_rows_past_the_end() {
    let db = db().await;
    let p = db.pool();
    let a = note(
        p,
        "A",
        &[
            "Release moves to Thursday.",
            "The budget is approved.",
            "Coffee.",
        ],
    )
    .await;
    let b = note(p, "B", &["Installer sign-off."]).await;
    index_all(p).await;
    let other = PendingRow {
        note_id: b,
        row_index: 0,
        text: "Installer sign-off.".into(),
        hash: text_hash("Installer sign-off."),
    };
    let at = generation(p).await.unwrap();
    store(p, "another-model", at, &[(other, vec![1.0])])
        .await
        .unwrap();
    sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
        .bind(serde_json::json!([{ "text": "Release moves to Thursday." }]).to_string())
        .bind(a)
        .execute(p)
        .await
        .unwrap();

    let removed = prune(p, MODEL).await.unwrap();
    assert_eq!(
        removed, 3,
        "two rows past the end of A and B's other-model vector"
    );
    let left: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT note_id, row_index, model FROM note_row_vectors ORDER BY note_id")
            .fetch_all(p)
            .await
            .unwrap();
    assert_eq!(left, vec![(a, 0, MODEL.to_owned())]);

    sqlx::query("DELETE FROM notes WHERE id = ?")
        .bind(a)
        .execute(p)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM note_row_vectors")
        .fetch_one(p)
        .await
        .unwrap();
    assert_eq!(count, 0, "a deleted note's vectors go with it");
}

#[tokio::test]
async fn a_vector_for_a_note_deleted_meanwhile_is_skipped() {
    let db = db().await;
    let p = db.pool();
    let id = note(p, "Gone", &["Release moves to Thursday."]).await;
    let at = generation(p).await.unwrap();
    let rows = pending(p, MODEL, 10).await.unwrap();
    sqlx::query("DELETE FROM notes WHERE id = ?")
        .bind(id)
        .execute(p)
        .await
        .unwrap();
    let made: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let v = embed(&row.text);
            (row, v)
        })
        .collect();
    assert_eq!(store(p, MODEL, at, &made).await.unwrap(), 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM note_row_vectors")
        .fetch_one(p)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn a_batch_that_finishes_after_a_clear_or_a_switch_off_stores_nothing() {
    // The review of 95f6dae: Remove cleared the index while a batch was being
    // embedded, and the batch then filled it again.
    let db = db().await;
    let p = db.pool();
    note(
        p,
        "Weekly",
        &["Release moves to Thursday.", "The budget is approved."],
    )
    .await;
    for teardown in ["clear", "invalidate"] {
        let at = generation(p).await.unwrap();
        let made = embedded(pending(p, MODEL, 10).await.unwrap());
        if teardown == "clear" {
            clear(p).await.unwrap();
        } else {
            invalidate(p).await.unwrap();
        }
        assert_eq!(store(p, MODEL, at, &made).await.unwrap(), 0, "{teardown}");
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM note_row_vectors")
            .fetch_one(p)
            .await
            .unwrap();
        assert_eq!(count, 0, "{teardown}");
    }
    // A batch started after the teardown is stored as usual.
    let at = generation(p).await.unwrap();
    let made = embedded(pending(p, MODEL, 10).await.unwrap());
    assert_eq!(store(p, MODEL, at, &made).await.unwrap(), 2);
}
