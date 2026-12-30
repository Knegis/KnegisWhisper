#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::transcript::Segment;

const MODEL: &str = "bge-m3-q8_0";

async fn pending(
    pool: &SqlitePool,
    model: &str,
    limit: usize,
) -> Result<Vec<PendingRow>, NoteError> {
    PendingPass::new(model).next(pool, limit).await
}

async fn db() -> kw_storage::Db {
    kw_storage::Db::open_in_memory().await.unwrap()
}

async fn note(pool: &SqlitePool, title: &str, rows: &[&str]) -> i64 {
    let transcript: Vec<Segment> = rows
        .iter()
        .enumerate()
        .map(|(i, text)| Segment {
            text: (*text).to_owned(),
            timestamp: Some(i as f64 * 5.0),
            end_timestamp: Some(i as f64 * 5.0 + 4.0),
            ..Default::default()
        })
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
    let mut pass = PendingPass::new(MODEL);
    loop {
        let rows = pass.next(pool, 32).await.unwrap();
        if rows.is_empty() {
            break;
        }
        store(pool, MODEL, at, &embedded(rows)).await.unwrap();
    }
}

#[tokio::test]
async fn a_pass_parses_each_note_once_across_2048_rows_in_every_layout() {
    for (note_count, rows_per_note) in [(1, 2048), (64, 32), (2048, 1)] {
        let db = db().await;
        let p = db.pool();
        let mut expected = Vec::new();
        for n in 0..note_count {
            let texts: Vec<_> = (0..rows_per_note)
                .map(|row| format!("Release {n}, row {row}."))
                .collect();
            let refs: Vec<_> = texts.iter().map(String::as_str).collect();
            let id = note(p, "Meeting", &refs).await;
            expected.extend((0..rows_per_note).map(|row| (id, row)));
        }
        expected.sort_unstable();
        let at = generation(p).await.unwrap();
        let mut pass = PendingPass::new(MODEL);
        PARSED_TRANSCRIPTS.with(|count| count.set(0));
        let mut seen = Vec::new();
        let mut batches = 0;
        loop {
            let batch = pass.next(p, 32).await.unwrap();
            if batch.is_empty() {
                break;
            }
            assert_eq!(batch.len(), 32);
            batches += 1;
            seen.extend(batch.iter().map(|row| (row.note_id, row.row_index)));
            assert_eq!(store(p, MODEL, at, &embedded(batch)).await.unwrap(), 32);
        }
        assert_eq!(batches, 64);
        assert_eq!(
            seen, expected,
            "each row exactly once, in note and row order"
        );
        assert!(pass.next(p, 32).await.unwrap().is_empty());
        // KNEG-589: the old code parsed every note 65 times (64 batches plus
        // the empty check): 65 / 4,160 / 133,120 parses. Now: 1 / 64 / 2,048.
        assert_eq!(PARSED_TRANSCRIPTS.with(std::cell::Cell::get), note_count);
    }
}

#[tokio::test]
async fn a_new_pass_returns_only_the_edited_row_in_each_note() {
    let db = db().await;
    let p = db.pool();
    let a = note(p, "A", &["Release", "Budget", "Coffee"]).await;
    let b = note(p, "B", &["Installer", "Thursday", "Approved"]).await;
    index_all(p).await;

    for (id, row) in [(a, 1), (b, 2)] {
        let raw: String = sqlx::query_scalar("SELECT transcript FROM notes WHERE id = ?")
            .bind(id)
            .fetch_one(p)
            .await
            .unwrap();
        let mut segments = transcript::parse_stored(Some(&raw)).unwrap();
        segments[row].set_text("Edited release");
        sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
            .bind(serde_json::to_string(&segments).unwrap())
            .bind(id)
            .execute(p)
            .await
            .unwrap();
    }
    let mut pass = PendingPass::new(MODEL);
    let changed = pass.next(p, 32).await.unwrap();
    assert_eq!(
        changed
            .iter()
            .map(|row| (row.note_id, row.row_index))
            .collect::<Vec<_>>(),
        vec![(a, 1), (b, 2)]
    );
    assert!(pass.next(p, 32).await.unwrap().is_empty());
    let at = generation(p).await.unwrap();
    assert_eq!(store(p, MODEL, at, &embedded(changed)).await.unwrap(), 2);
    assert!(PendingPass::new(MODEL)
        .next(p, 32)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn meaning_hits_use_the_production_transcript_clock() {
    // KNEG-590: serialising Segment writes timestamp, never the old fixture's start.
    for (timestamps, expected) in [
        ([Some(12.5), None], [Some(12.5), None]),
        (
            [Some(1_700_000_000_000.0), Some(1_700_000_007_000.0)],
            [Some(0.0), Some(7.0)],
        ),
    ] {
        let db = db().await;
        let p = db.pool();
        let segments: Vec<_> = timestamps
            .into_iter()
            .map(|timestamp| Segment {
                text: "  Release Thursday.  ".to_owned(),
                timestamp,
                ..Default::default()
            })
            .collect();
        let created_at = "2026-12-08 10:00:00";
        sqlx::query("INSERT INTO notes(title, note_type, transcript, created_at) VALUES ('Meeting', 'meeting', ?, ?)")
            .bind(serde_json::to_string(&segments).unwrap())
            .bind(created_at)
            .execute(p)
            .await
            .unwrap();
        index_all(p).await;
        let hits = search(p, MODEL, &embed("Release Thursday"), 10, 0.3)
            .await
            .unwrap();
        assert_eq!(hits.len(), 2);
        let playable = transcript::rows(
            &segments,
            &NoteMeta {
                created_at: Some(created_at.to_owned()),
                ..Default::default()
            },
            &Default::default(),
            &Default::default(),
        );
        for hit in hits {
            assert_eq!(hit.start_seconds, expected[hit.row_index]);
            assert_eq!(hit.start_seconds, playable[hit.row_index].start_seconds);
            assert_eq!(
                hit.text, segments[hit.row_index].text,
                "stored text is not trimmed"
            );
        }
    }
}

#[tokio::test]
async fn unreadable_transcripts_have_no_pending_rows_counts_or_hits() {
    let db = db().await;
    let p = db.pool();
    let id = note(p, "Meeting", &["Release Thursday"]).await;
    index_all(p).await;
    // Valid JSON that the former Value reader accepted, but Segment cannot open.
    for raw in [
        r#"[{"text":"Release Thursday","timestamp":"invalid"}]"#,
        "not json",
    ] {
        sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
            .bind(raw)
            .bind(id)
            .execute(p)
            .await
            .unwrap();
        assert!(pending(p, MODEL, 32).await.unwrap().is_empty());
        assert_eq!(
            counts(p, MODEL).await.unwrap(),
            IndexCounts {
                indexed: 0,
                total: 0
            }
        );
        assert!(search(p, MODEL, &embed("Release Thursday"), 10, 0.3)
            .await
            .unwrap()
            .is_empty());
    }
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

    let edited = serde_json::json!([{ "timestamp": 0.0, "text": "Release moves to Friday." }, { "text": "" }, { "timestamp": 10.0, "text": "The budget is approved." }]);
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
async fn limited_search_bounds_vector_pages_and_parses_only_competitive_notes() {
    let db = db().await;
    let p = db.pool();
    let page = usize::try_from(VECTOR_PAGE).unwrap();
    let rows = vec!["release"; page + 3];
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(note(p, "Meeting", &rows).await);
    }
    index_all(p).await;

    for (word, limit, expected, parsed) in [
        ("release", 5, 5, 3),
        ("coffee", 5, 0, 0),
        ("release", 0, 0, 0),
    ] {
        let query = embed(word);
        let bytes = std::mem::size_of_val(query.as_slice());
        SEARCH_WORK.with(|v| v.set(SearchWork::default()));
        PARSED_TRANSCRIPTS.with(|v| v.set(0));
        let started = std::time::Instant::now();
        let hits = search(p, MODEL, &query, limit, 0.42).await.unwrap();
        let elapsed = started.elapsed();
        let work = SEARCH_WORK.with(std::cell::Cell::get);
        let opened = PARSED_TRANSCRIPTS.with(std::cell::Cell::get);
        eprintln!(
            "hits={} parsed={opened} {work:?} elapsed={elapsed:?}",
            hits.len()
        );
        assert_eq!(hits.len(), expected);
        assert_eq!(opened, parsed);
        assert_eq!(work.notes_read, parsed);
        let vectors = if limit == 0 {
            0
        } else {
            ids.len() * rows.len()
        };
        assert_eq!(work.vector_bytes, vectors * bytes);
        assert_eq!(work.largest_page_bytes, page.min(vectors) * bytes);
        if !hits.is_empty() {
            assert_eq!(
                hits.iter()
                    .map(|h| (h.note_id, h.row_index))
                    .collect::<Vec<_>>(),
                [
                    (ids[0], 0),
                    (ids[0], 1),
                    (ids[1], 0),
                    (ids[1], 1),
                    (ids[2], 0)
                ]
            );
        }
    }
}

#[tokio::test]
async fn search_fills_the_limit_after_a_whole_page_of_stale_leaders() {
    let db = db().await;
    let p = db.pool();
    let stale = usize::try_from(VECTOR_PAGE).unwrap() + 1;
    let mut rows = vec!["release"; stale];
    rows.extend(["release budget", "release Thursday", "release approved"]);
    let long = note(p, "Long", &rows).await;
    let tied = note(p, "Tied", &["release coffee"]).await;
    let first = note(p, "Best", &["release"]).await;
    let last = note(p, "Last", &["release installer"]).await;
    note(p, "Not needed", &["release approved"]).await;
    index_all(p).await;
    sqlx::query(
        "UPDATE note_row_vectors SET text_hash = 'old' WHERE note_id = ? AND row_index < ?",
    )
    .bind(long)
    .bind(i64::try_from(stale).unwrap())
    .execute(p)
    .await
    .unwrap();
    PARSED_TRANSCRIPTS.with(|v| v.set(0));
    let hits = search(p, MODEL, &embed("release"), 5, 0.42).await.unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| (h.note_id, h.row_index))
            .collect::<Vec<_>>(),
        [
            (first, 0),
            (long, stale),
            (long, stale + 1),
            (tied, 0),
            (last, 0)
        ]
    );
    assert_eq!(PARSED_TRANSCRIPTS.with(std::cell::Cell::get), 4);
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
async fn a_prune_with_nothing_to_remove_does_not_need_the_write_lock() {
    // The worker prunes at least once a minute. A prune that takes SQLite's only
    // write lock for that makes every save in the application wait, and here it
    // fails itself with "database is locked".
    let dir = tempfile::tempdir().unwrap();
    let db = kw_storage::Db::open(&dir.path().join("notes.db"))
        .await
        .unwrap();
    let p = db.pool();
    note(p, "Weekly", &["Release moves to Thursday."]).await;
    index_all(p).await;

    let saving = p.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert_eq!(prune(p, MODEL).await.unwrap(), 0);
    saving.rollback().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn a_prune_stops_at_its_limit_and_the_next_one_goes_on() {
    // Removing does take the write lock, and each vector is 4 KB to overwrite.
    // So the rest of a long meeting in Trash waits for the next pass.
    let db = db().await;
    let p = db.pool();
    let limit = u64::try_from(PRUNE_LIMIT).unwrap();
    let texts: Vec<_> = (0..=limit).map(|row| format!("Release {row}.")).collect();
    let rows: Vec<_> = texts.iter().map(String::as_str).collect();
    let id = note(p, "Meeting", &rows).await;
    index_all(p).await;
    assert!(crate::trash::trash(p, id).await.unwrap());

    for removed in [limit, 1, 0] {
        assert_eq!(prune(p, MODEL).await.unwrap(), removed);
    }
}

#[tokio::test]
async fn a_note_restored_while_a_prune_waits_is_indexed_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = kw_storage::Db::open(&dir.path().join("notes.db"))
        .await
        .unwrap();
    let p = db.pool();
    let id = note(p, "Weekly", &["Release moves to Thursday."]).await;
    index_all(p).await;
    assert!(crate::trash::trash(p, id).await.unwrap());

    // The prune still reads the note as in Trash, and its delete then waits for
    // this to end. The vector may go although the note is back.
    let mut restoring = p.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE notes SET trashed_at = NULL WHERE id = ?")
        .bind(id)
        .execute(&mut *restoring)
        .await
        .unwrap();
    let (pruned, ()) = tokio::join!(prune(p, MODEL), async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        restoring.commit().await.unwrap();
    });
    pruned.unwrap();

    index_all(p).await;
    assert_eq!(
        counts(p, MODEL).await.unwrap(),
        IndexCounts {
            indexed: 1,
            total: 1
        }
    );
    db.close().await;
}

#[tokio::test]
async fn prune_removes_every_vector_of_a_note_without_rows() {
    let db = db().await;
    let p = db.pool();
    let kept = note(p, "Kept", &["Release moves to Thursday."]).await;
    // None of these leaves a line that a search could show.
    for change in [
        "trashed_at = CURRENT_TIMESTAMP",
        "transcript = NULL",
        "transcript = 'not json'",
        r#"transcript = '{"text":"Release"}'"#,
    ] {
        let id = note(p, "Weekly", &["Release moves to Thursday."]).await;
        index_all(p).await;
        sqlx::query(&format!("UPDATE notes SET {change} WHERE id = ?"))
            .bind(id)
            .execute(p)
            .await
            .unwrap();
        assert_eq!(prune(p, MODEL).await.unwrap(), 1, "{change}");
        let left: Vec<i64> = sqlx::query_scalar("SELECT note_id FROM note_row_vectors")
            .fetch_all(p)
            .await
            .unwrap();
        assert_eq!(left, [kept], "{change}");
    }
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
        let mut pass = PendingPass::new(MODEL);
        let made = embedded(pass.next(p, 10).await.unwrap());
        assert_eq!(made.len(), 2);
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
