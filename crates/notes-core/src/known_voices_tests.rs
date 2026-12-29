#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{notes, speakers};
use kw_storage::Db;

#[cfg(all(windows, debug_assertions))]
#[test]
#[ignore = "reads a private meeting fixture from stdin"]
fn replay_preview() {
    let (profiles, samples): (References, Vec<Sample>) =
        serde_json::from_reader(std::io::stdin()).unwrap();
    let profiles: References = profiles
        .into_iter()
        .map(|(id, v)| (id, normalize(&v).unwrap()))
        .collect();
    let p = preview_policy(true, true).unwrap();
    let results: Vec<_> = match_meeting(samples.iter(), &profiles, p)
        .into_iter()
        .map(|(s, id)| (&s.speaker_id, choose_consistent(s, &profiles, p), id))
        .collect();
    println!("RESULT={}", serde_json::to_string(&results).unwrap());
}
#[cfg(all(windows, debug_assertions))]
#[test]
fn preview_requires_both_build_opt_in_and_profile_isolation() {
    assert!(preview_policy(false, false).is_none());
    assert!(preview_policy(true, false).is_none());
    assert!(preview_policy(false, true).is_none());
    let preview = preview_policy(true, true).unwrap();
    assert_eq!(preview.min_seconds, 3.0);
    assert_eq!(preview.margin, 0.03);
    assert!(active_policy().is_none());
}

fn vector(index: usize) -> Vec<f32> {
    let mut v = vec![0.0; DIM];
    v[index] = 1.0;
    v
}
fn policy() -> Policy {
    Policy {
        threshold: 0.9,
        margin: 0.1,
        min_seconds: 3.0,
        recover_fragments: true,
    }
}
fn sample(speaker: &str, index: usize) -> Sample {
    Sample {
        speaker_id: speaker.into(),
        embedding: vector(index),
        chunks: vec![vector(index)],
        seconds: 5.0,
    }
}

fn angled(name: &str, score: f32, seconds: f64) -> Sample {
    let mut v = vector(0);
    v[0] = score;
    v[1] = (1.0 - score * score).sqrt();
    Sample {
        speaker_id: name.into(),
        embedding: v.clone(),
        chunks: vec![v],
        seconds,
    }
}

fn recovery_policy() -> Policy {
    Policy {
        threshold: 0.525_430_74,
        margin: 0.03,
        ..policy()
    }
}

#[test]
fn guest_fragment_stays_unnamed_even_when_it_matches_both_references() {
    let p = recovery_policy();
    let a = angled("a", 0.73, 27.0);
    let b = angled("b", 0.71, 9.0);
    let guest = angled("guest", 0.45, 12.0);
    let fragment = angled("fragment", 0.49, 3.1);
    let profiles = [(1, vector(0))];
    for inputs in [[&a, &b, &fragment, &guest], [&b, &a, &guest, &fragment]] {
        let results = match_meeting(inputs.into_iter(), &profiles, p);
        assert_eq!(
            results.iter().map(|(_, id)| *id).collect::<Vec<_>>(),
            vec![Some(1), Some(1), None, None]
        );
    }
}

#[test]
fn single_chunk_needs_one_strong_reference_and_explicit_opt_in() {
    let p = recovery_policy();
    let profiles = [(1, vector(0))];
    let a = angled("a", 0.73, 27.0);
    let b = angled("b", 0.71, 9.0);
    let predict =
        |s: &Sample, policy| match_meeting([&a, &b, s].into_iter(), &profiles, policy)[2].1;
    let mut fragment = angled("fragment", 0.49, 3.1);
    assert_eq!(
        predict(
            &fragment,
            Policy {
                recover_fragments: false,
                ..p
            }
        ),
        None
    );
    assert_eq!(predict(&fragment, p), Some(1));
    fragment.embedding[1] = 0.36;
    fragment.embedding[2] = (1.0_f32 - 0.49 * 0.49 - 0.36 * 0.36).sqrt();
    fragment.chunks = vec![fragment.embedding.clone()];
    for r in [&a, &b] {
        assert!((0.55..0.65).contains(&cosine(&fragment.embedding, &r.embedding)));
    }
    assert_eq!(predict(&fragment, p), None);
}

#[test]
fn conflicting_local_chunk_vetoes_even_without_a_direct_vote() {
    let profiles = [(1, vector(0)), (2, vector(2))];
    let a = angled("a", 0.73, 12.0);
    let b = angled("b", 0.71, 9.0);
    let other = |name| {
        let mut s = angled(name, 0.71, 10.0);
        s.embedding.swap(0, 2);
        s.embedding.swap(1, 3);
        s.chunks = vec![s.embedding.clone()];
        s
    };
    let c = other("c");
    let d = other("d");
    let predict = |s: &Sample| {
        match_meeting(
            [&a, &b, &c, &d, s].into_iter(),
            &profiles,
            recovery_policy(),
        )[4]
        .1
    };
    let mut fragment = angled("fragment", 0.49, 5.0);
    assert_eq!(predict(&fragment), Some(1));
    fragment.chunks.push(vector(3));
    assert_eq!(predict(&fragment), None);
}

#[test]
fn short_recovery_requires_distinct_strong_direct_groups_and_consistent_evidence() {
    let p = recovery_policy();
    let profiles = vec![(1, vector(0)), (2, vector(2))];
    let a = angled("a", 0.73, 27.0);
    let b = angled("b", 0.71, 9.0);
    let near = angled("near", 0.49, 3.1);
    let mut no_direct_vote = angled("weak", 0.536, 3.5);
    no_direct_vote.chunks = vec![angled("chunk", 0.46, 1.0).embedding];
    let predict = |items: &[&Sample]| {
        match_meeting(items.iter().copied(), &profiles, p)
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>()
    };
    assert_eq!(predict(&[&near, &a, &b]), vec![Some(1); 3]);
    let mut divergent = b.clone();
    divergent.embedding[1] *= -1.0;
    divergent.chunks = vec![divergent.embedding.clone()];
    assert!(
        meeting_references(&[(&a, Some(1)), (&divergent, Some(1))], &profiles, p)[0].is_empty()
    );
    assert_eq!(predict(&[&a, &no_direct_vote, &b]), vec![Some(1); 3]);
    // Both unresolved groups are closer to each other than to the references.
    assert_eq!(
        predict(&[&near, &a, &no_direct_vote, &b]),
        vec![None, Some(1), None, Some(1)]
    );
    for other in [&a, &angled("short", 0.71, 5.9), &angled("weak", 0.60, 9.0)] {
        assert_eq!(
            predict(&[&a, other, &near, &no_direct_vote]),
            vec![Some(1), Some(1), None, None]
        );
    }
    let mut conflict = near.clone();
    conflict.chunks.push(vector(2));
    let mut empty = near.clone();
    empty.chunks.clear();
    let mut ambiguous = near.clone();
    ambiguous.embedding[2] = 0.49;
    ambiguous.embedding[1] = (1.0_f32 - 2.0 * 0.49 * 0.49).sqrt();
    for rejected in [
        conflict,
        empty,
        ambiguous,
        angled("far", 0.44, 4.0),
        angled("long", 0.49, 6.1),
    ] {
        assert_eq!(predict(&[&a, &b, &rejected]), vec![Some(1), Some(1), None]);
    }
    assert_eq!(
        predict(&[&a, &b, &angled("tiny", 0.49, 2.9)]),
        vec![Some(1); 2]
    );
}

#[test]
fn both_references_must_support_the_same_chunk() {
    let p = recovery_policy();
    let a = angled("a", 0.82, 10.0);
    let mut b = angled("b", 0.82, 9.0);
    b.embedding.swap(1, 2);
    b.chunks = vec![b.embedding.clone()];
    let mut short = angled("short", 0.49, 3.5);
    short.embedding[1] = (short.embedding[1].powi(2) / 2.0).sqrt();
    short.embedding[2] = short.embedding[1];
    short.chunks = vec![vector(1), vector(2)];
    let profiles = [(1, vector(0))];
    let predict = |s: &Sample| match_meeting([&a, &b, s].into_iter(), &profiles, p)[2].1;
    assert_eq!(predict(&short), None);
    short.chunks.push(short.embedding.clone());
    assert_eq!(predict(&short), Some(1));
}

#[tokio::test]
async fn recovery_is_local_and_respects_manual_corrections() {
    let db = enabled_db().await;
    let enrollment = note(&db).await;
    save(&db, enrollment, &[sample("speaker_0", 0)]).await;
    remember(&db, enrollment, "Ada", None, 5.0).await.unwrap();
    let groups = [
        angled("speaker_1", 0.95, 10.0),
        angled("speaker_2", 0.96, 7.0),
        angled("speaker_3", 0.49, 4.0),
    ];
    let first = note(&db).await;
    save_with_policy(&db, first, &groups, recovery_policy()).await;
    assert_eq!(
        speakers::mappings(db.pool(), first).await.unwrap()["speaker_3"],
        "Ada"
    );
    let next = note(&db).await;
    save_with_policy(&db, next, &groups[2..], recovery_policy()).await;
    assert!(speakers::mappings(db.pool(), next)
        .await
        .unwrap()
        .is_empty());
    speakers::rename(db.pool(), next, "speaker_1", "Bea")
        .await
        .unwrap();
    save_with_policy(&db, next, &groups, recovery_policy()).await;
    let names = speakers::mappings(db.pool(), next).await.unwrap();
    assert_eq!(names["speaker_1"], "Bea");
    assert_eq!(names["speaker_2"], "Ada");
    assert!(!names.contains_key("speaker_3"));
    let (count, bytes): (i64, Vec<u8>) =
        sqlx::query_as("SELECT sample_count, embedding FROM speaker_profiles")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(decode(&bytes).unwrap(), vector(0));
}
#[test]
fn agreement_requires_support_and_rejects_a_conflicting_minority() {
    let profiles = [(1, vector(0)), (2, vector(1))];
    let mut s = sample("speaker_0", 0);
    s.chunks = vec![vector(2)];
    assert_eq!(choose_consistent(&s, &profiles, policy()), None);
    s.chunks.extend([vector(0), vector(0)]);
    assert_eq!(choose_consistent(&s, &profiles, policy()), Some(1));
    s.chunks.push(vector(1));
    assert_eq!(choose_consistent(&s, &profiles, policy()), None);
    s.chunks.clear();
    assert_eq!(choose_consistent(&s, &profiles, policy()), None);
}

async fn note(db: &Db) -> i64 {
    notes::create(db.pool(), &notes::NewNote::default())
        .await
        .unwrap()
}
fn provenance(id: i64) -> Source {
    Source {
        storage_key: format!("meeting-{id}.wav"),
        sha256: "a".repeat(64),
        pipeline: MODEL_ID.into(),
        duration: 10.0,
        turns: vec![VoiceTurn {
            start_seconds: 0.0,
            end_seconds: 5.0,
            speaker: 0,
        }],
    }
}
async fn remember(
    db: &Db,
    id: i64,
    name: &str,
    replace: Option<i64>,
    seconds: f64,
) -> Result<i64, StorageError> {
    let mut sample = sample("speaker_0", 0);
    sample.seconds = seconds;
    enroll(
        db.pool(),
        id,
        "speaker_0",
        name,
        replace,
        policy(),
        &sample,
        &provenance(id),
        generation(db.pool()).await?,
    )
    .await
}
async fn save(db: &Db, id: i64, samples: &[Sample]) {
    save_with_policy(db, id, samples, policy()).await;
}
async fn save_with_policy(db: &Db, id: i64, samples: &[Sample], p: Policy) {
    let analysis = Analysis {
        samples: samples.to_vec(),
        source: Some(provenance(id)),
        generation: generation(db.pool()).await.unwrap(),
        warning: None,
    };
    // Tests model an attached recording; extraction itself is tested by the worker suite.
    sqlx::query("INSERT OR IGNORE INTO note_recordings(note_id,storage_key) VALUES(?,?)")
        .bind(id)
        .bind(format!("meeting-{id}.wav"))
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.pool().begin().await.unwrap();
    persist(&mut tx, id, &analysis, p).await.unwrap();
    tx.commit().await.unwrap();
}
async fn enabled_db() -> Db {
    let db = Db::open_in_memory().await.unwrap();
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &true)
        .await
        .unwrap();
    db
}

#[test]
fn matcher_rejects_invalid_ambiguous_and_unknown_vectors() {
    assert!(normalize(&vec![0.0; DIM]).is_none());
    assert!(normalize(&vec![1.0; 512]).is_none());
    assert_eq!(DIM, 256);
    assert!(normalize(&vec![f32::NAN; DIM]).is_none());
    assert!(decode(&[0; 4]).is_none());
    assert_eq!(choose(&vector(0), &[(1, vector(0))], policy()), Some(1));
    assert_eq!(choose(&vector(1), &[(1, vector(0))], policy()), None);
    assert_eq!(
        choose(&vector(0), &[(1, vector(0)), (2, vector(0))], policy()),
        None
    );
    assert_eq!(
        choose(
            &vector(0),
            &[(1, vector(0))],
            Policy {
                threshold: f32::NAN,
                ..policy()
            }
        ),
        None
    );
    assert!(
        RELEASE_POLICY.is_none(),
        "Do not enable without a reviewed evaluation report"
    );
}
#[tokio::test]
async fn explicit_enrollment_is_idempotent_and_matches_multiple_clusters() {
    let db = enabled_db().await;
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    let id = remember(&db, a, "Ada", None, 5.0).await.unwrap();
    assert_eq!(remember(&db, a, "Ada", None, 5.0).await.unwrap(), id);
    assert!(remember(&db, a, "Bea", None, 5.0).await.is_err());
    let b = note(&db).await;
    save(
        &db,
        b,
        &[
            sample("speaker_2", 0),
            sample("speaker_4", 0),
            sample("speaker_3", 1),
        ],
    )
    .await;
    let mappings = speakers::mappings(db.pool(), b).await.unwrap();
    assert_eq!(mappings.len(), 2);
    assert_eq!(mappings["speaker_4"], "Ada");
    assert_eq!(list(db.pool()).await.unwrap().len(), 1);
    let count: i64 = sqlx::query_scalar("SELECT sample_count FROM speaker_profiles WHERE id=?")
        .bind(id)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    speakers::rename(db.pool(), b, "speaker_2", "Bea")
        .await
        .unwrap();
    speakers::rename(db.pool(), b, "speaker_4", "")
        .await
        .unwrap();
    save(&db, b, &[sample("speaker_2", 0), sample("speaker_4", 0)]).await;
    let mappings = speakers::mappings(db.pool(), b).await.unwrap();
    assert_eq!(mappings.len(), 1);
    assert_eq!(mappings["speaker_2"], "Bea");
    rename(db.pool(), id, "Ada new").await.unwrap();
    assert_eq!(
        speakers::mappings(db.pool(), a).await.unwrap()["speaker_0"],
        "Ada"
    );
    delete(db.pool(), id).await.unwrap();
    assert!(list(db.pool()).await.unwrap().is_empty());
    let cached: i64 = sqlx::query_scalar("SELECT count(*) FROM note_speaker_embeddings")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(cached, 0);
    assert!(source(db.pool(), a).await.is_ok());
    assert_eq!(
        speakers::mappings(db.pool(), a).await.unwrap()["speaker_0"],
        "Ada"
    );
}
#[tokio::test]
async fn disabled_short_and_legacy_samples_are_not_used() {
    let db = Db::open_in_memory().await.unwrap();
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    assert!(remember(&db, a, "Ada", None, 5.0).await.is_err());
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &true)
        .await
        .unwrap();
    let mut short = sample("speaker_0", 0);
    short.seconds = 0.5;
    save(&db, a, &[short]).await;
    assert!(remember(&db, a, "Ada", None, 0.5).await.is_err());
    sqlx::query("INSERT INTO speaker_profiles(display_name,embedding) VALUES('Legacy',?)")
        .bind(encode(&vector(0)).unwrap())
        .execute(db.pool())
        .await
        .unwrap();
    save(&db, a, &[sample("speaker_0", 0)]).await;
    assert!(speakers::mappings(db.pool(), a).await.unwrap().is_empty());
    assert!(!list(db.pool()).await.unwrap()[0].compatible);
    let id = remember(&db, a, "Ada", None, 5.0).await.unwrap();
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &false)
        .await
        .unwrap();
    let b = note(&db).await;
    save(&db, b, &[sample("speaker_0", 0)]).await;
    assert!(speakers::mappings(db.pool(), b).await.unwrap().is_empty());
    assert_eq!(list(db.pool()).await.unwrap().len(), 2);
    assert!(remember(&db, a, "Ada", Some(id), 5.0).await.is_err());
}
#[tokio::test]
async fn enrolled_identity_survives_database_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("voices.sqlite");
    let db = Db::open(&path).await.unwrap();
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &true)
        .await
        .unwrap();
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    remember(&db, a, "Ada", None, 5.0).await.unwrap();
    db.pool().close().await;
    drop(db);
    let db = Db::open(&path).await.unwrap();
    assert!(enabled(db.pool()).await);
    let b = note(&db).await;
    save(&db, b, &[sample("speaker_7", 0)]).await;
    assert_eq!(
        speakers::mappings(db.pool(), b).await.unwrap()["speaker_7"],
        "Ada"
    );
}

#[tokio::test]
async fn stale_jobs_cannot_restore_forgotten_or_disabled_voices() {
    let db = enabled_db().await;
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    let id = remember(&db, a, "Ada", None, 5.0).await.unwrap();
    let before = generation(db.pool()).await.unwrap();
    delete(db.pool(), id).await.unwrap();
    assert!(enroll(
        db.pool(),
        a,
        "speaker_0",
        "Ada",
        None,
        policy(),
        &sample("speaker_0", 0),
        &provenance(a),
        before
    )
    .await
    .is_err());
    let b = note(&db).await;
    let stale = Analysis {
        samples: vec![sample("speaker_0", 0)],
        source: Some(provenance(b)),
        generation: before,
        warning: None,
    };
    let mut tx = db.pool().begin().await.unwrap();
    persist(&mut tx, b, &stale, policy()).await.unwrap();
    tx.commit().await.unwrap();
    assert!(source(db.pool(), b).await.is_err());
    let before = generation(db.pool()).await.unwrap();
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &false)
        .await
        .unwrap();
    kw_storage::settings::set(db.pool(), KNOWN_VOICES_ENABLED_KEY, &true)
        .await
        .unwrap();
    assert!(enroll(
        db.pool(),
        a,
        "speaker_0",
        "Ada",
        None,
        policy(),
        &sample("speaker_0", 0),
        &provenance(a),
        before
    )
    .await
    .is_err());
    assert!(list(db.pool()).await.unwrap().is_empty());
}
#[tokio::test]
async fn a_voice_is_not_remembered_from_a_speaker_whose_lines_were_moved() {
    // KNEG-578. The sample is cut at the analysis's turns, so it still holds
    // the person whose lines were moved away.
    let db = enabled_db().await;
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
        .bind(r#"[{"text":"Hi","speaker":"added_1","detected":{"speaker":"speaker_0"}}]"#)
        .bind(a)
        .execute(db.pool())
        .await
        .unwrap();
    let refused = remember(&db, a, "Ada", None, 5.0).await.unwrap_err();
    assert!(refused.to_string().contains("Lines were moved"));
    assert!(list(db.pool()).await.unwrap().is_empty());
}

#[tokio::test]
async fn enrollment_rechecks_recording_metadata_and_repeated_manual_corrections() {
    let db = enabled_db().await;
    let a = note(&db).await;
    save(&db, a, &[sample("speaker_0", 0)]).await;
    speakers::rename(db.pool(), a, "speaker_0", "First edit")
        .await
        .unwrap();
    let before = generation(db.pool()).await.unwrap();
    speakers::rename(db.pool(), a, "speaker_0", "Second edit")
        .await
        .unwrap();
    assert!(enroll(
        db.pool(),
        a,
        "speaker_0",
        "Ada",
        None,
        policy(),
        &sample("speaker_0", 0),
        &provenance(a),
        before
    )
    .await
    .is_err());
    assert_eq!(
        speakers::mappings(db.pool(), a).await.unwrap()["speaker_0"],
        "Second edit"
    );
    let mut changed = provenance(a);
    changed.turns[0].speaker = 1;
    assert!(enroll(
        db.pool(),
        a,
        "speaker_0",
        "Ada",
        None,
        policy(),
        &sample("speaker_0", 0),
        &changed,
        generation(db.pool()).await.unwrap()
    )
    .await
    .is_err());
    sqlx::query("DELETE FROM note_recordings WHERE note_id=?")
        .bind(a)
        .execute(db.pool())
        .await
        .unwrap();
    assert!(remember(&db, a, "Ada", None, 5.0).await.is_err());
    assert!(list(db.pool()).await.unwrap().is_empty());
}

#[tokio::test]
async fn mixed_speakers_cannot_be_automatically_matched_after_a_correction() {
    let db = enabled_db().await;
    let source = note(&db).await;
    save(&db, source, &[sample("speaker_0", 0)]).await;
    remember(&db, source, "Ada", None, 5.0).await.unwrap();
    let edited = note(&db).await;
    sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
        .bind(r#"[{"text":"First","speaker":"speaker_0"},{"text":"Reassigned","speaker":"added_1","detected":{"speaker":"speaker_0"}},{"text":"Unaffected","speaker":"speaker_2"}]"#)
        .bind(edited)
        .execute(db.pool())
        .await
        .unwrap();
    save(
        &db,
        edited,
        &[sample("speaker_0", 0), sample("speaker_2", 0)],
    )
    .await;
    let names = speakers::mappings(db.pool(), edited).await.unwrap();
    assert_eq!(names.get("speaker_2").map(String::as_str), Some("Ada"));
    assert!(
        !names.contains_key("speaker_0"),
        "mixed source received a match: {names:?}"
    );
}
