use super::*;
use crate::notes::{self, NewNote};
use crate::speaker_labels::Request;
use crate::{speakers, summary};
use kw_storage::Db;

/// What the speaker-labels job saves: two people, and the first one's label on
/// a line the second one said (the third).
const LABELLED: &str = r#"[{"text":"Shall we start?","timestamp":0.0,"endTimestamp":2.0,"speaker":"speaker_0","speakerName":"Speaker 1","speakerIsPlaceholder":true,"source":null},{"text":"Yes, the budget first.","timestamp":2.0,"endTimestamp":4.0,"speaker":"speaker_1","speakerName":"Speaker 2","speakerIsPlaceholder":true,"source":null},{"text":"I have the numbers.","timestamp":4.0,"endTimestamp":6.0,"speaker":"speaker_0","speakerName":"Speaker 1","speakerIsPlaceholder":true,"source":null}]"#;

async fn meeting(db: &Db, transcript: &str) -> i64 {
    notes::create(
        db.pool(),
        &NewNote {
            title: "Meeting".into(),
            note_type: Some("meeting".into()),
            transcript: Some(transcript.into()),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

async fn stored(db: &Db, id: i64) -> String {
    notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap()
        .transcript
        .unwrap()
}

async fn segments(db: &Db, id: i64) -> Vec<Segment> {
    transcript::parse_stored(Some(&stored(db, id).await)).unwrap()
}

/// The lines at `indexes`, as the screen shows them now.
async fn shown(db: &Db, id: i64, indexes: &[usize]) -> Vec<MovedLine> {
    let segments = segments(db, id).await;
    indexes
        .iter()
        .map(|&index| MovedLine {
            index,
            speaker_id: segments[index].addressable_speaker().map(str::to_owned),
            text: segments[index].text.clone(),
        })
        .collect()
}

async fn speaker_ids(db: &Db, id: i64) -> Vec<Option<String>> {
    segments(db, id)
        .await
        .into_iter()
        .map(|segment| segment.speaker)
        .collect()
}

async fn names(db: &Db, id: i64) -> Vec<Option<String>> {
    let mappings = speakers::mappings(db.pool(), id).await.unwrap();
    transcript::rows(
        &segments(db, id).await,
        &transcript::NoteMeta::default(),
        &mappings,
        &SpeakerLabels::default(),
    )
    .into_iter()
    .map(|row| row.speaker)
    .collect()
}

fn to(id: &str) -> MoveTarget {
    MoveTarget::Speaker { id: id.into() }
}

fn new(name: &str) -> MoveTarget {
    MoveTarget::New { name: name.into() }
}

async fn go(db: &Db, id: i64, indexes: &[usize], target: MoveTarget) -> Result<(), String> {
    move_lines(db.pool(), id, &shown(db, id, indexes).await, &target)
        .await
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn one_label_shared_by_two_people_is_split() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    speakers::rename(db.pool(), id, "speaker_0", "Axel")
        .await
        .unwrap();

    go(&db, id, &[2], new("  Anna   Berg ")).await.unwrap();

    assert_eq!(
        names(&db, id).await,
        [
            Some("Axel".into()),
            Some("Speaker 2".into()),
            Some("Anna Berg".into())
        ]
    );
    // Hers alone: naming her again changes no other line.
    speakers::rename(db.pool(), id, "added_1", "Bodil")
        .await
        .unwrap();
    assert_eq!(names(&db, id).await[0], Some("Axel".into()));
    assert_eq!(names(&db, id).await[2], Some("Bodil".into()));
    // With no name she is still told apart.
    speakers::rename(db.pool(), id, "added_1", "")
        .await
        .unwrap();
    assert_eq!(names(&db, id).await[2], Some("Added speaker 1".into()));
}

#[tokio::test]
async fn lines_go_to_a_speaker_already_in_the_note_and_the_rest_stay_byte_for_byte() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    go(&db, id, &[2], to("speaker_1")).await.unwrap();

    assert_eq!(
        speaker_ids(&db, id).await,
        [
            Some("speaker_0".into()),
            Some("speaker_1".into()),
            Some("speaker_1".into())
        ]
    );
    let kept = LABELLED.split(r#"{"text":"I have"#).next().unwrap();
    assert!(stored(&db, id).await.starts_with(kept));
}

#[tokio::test]
async fn one_person_under_two_labels_is_merged() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    go(&db, id, &[0, 2], to("speaker_1")).await.unwrap();
    assert!(speaker_ids(&db, id)
        .await
        .iter()
        .all(|speaker| speaker.as_deref() == Some("speaker_1")));
}

#[tokio::test]
async fn a_line_is_put_back_as_it_was_however_often_it_moved() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    go(&db, id, &[2], new("Anna")).await.unwrap();
    go(&db, id, &[2], to("speaker_1")).await.unwrap();
    assert_eq!(speaker_ids(&db, id).await[2].as_deref(), Some("speaker_1"));
    go(&db, id, &[2], MoveTarget::Detected).await.unwrap();
    assert_eq!(stored(&db, id).await, LABELLED);

    // Giving it back by name is the same thing.
    go(&db, id, &[2], to("speaker_1")).await.unwrap();
    go(&db, id, &[2], to("speaker_0")).await.unwrap();
    assert_eq!(stored(&db, id).await, LABELLED);

    // Lines nobody moved have nothing to put back.
    go(&db, id, &[0, 1], MoveTarget::Detected).await.unwrap();
    assert_eq!(stored(&db, id).await, LABELLED);
}

#[tokio::test]
async fn a_name_typed_on_the_line_gives_way_and_comes_back() {
    // An imported transcript carries names on its lines, and fields this
    // application does not write.
    let raw = r#"[{"text":"Hello","speakerName":"Grace","confidence":0.93},{"text":"Hi","speaker":"speaker_0"}]"#;
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, raw).await;
    go(&db, id, &[0], to("speaker_0")).await.unwrap();
    assert_eq!(names(&db, id).await[0], Some("Speaker 1".into()));
    assert!(stored(&db, id).await.contains(r#""confidence":0.93"#));
    go(&db, id, &[0], MoveTarget::Detected).await.unwrap();
    assert_eq!(names(&db, id).await[0], Some("Grace".into()));
    assert!(segments(&db, id).await[0].detected.is_none());
}

#[tokio::test]
async fn someone_new_who_is_already_there_is_not_added_twice() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    go(&db, id, &[0], new("Anna")).await.unwrap();
    go(&db, id, &[2], new("anna")).await.unwrap();
    assert_eq!(speaker_ids(&db, id).await[2].as_deref(), Some("added_1"));
    // A speaker nobody named is there under the name the screen gives them.
    go(&db, id, &[2], new("Speaker 2")).await.unwrap();
    assert_eq!(speaker_ids(&db, id).await[2].as_deref(), Some("speaker_1"));
    // A second new person is told apart from the first.
    go(&db, id, &[2], new("Bodil")).await.unwrap();
    assert_eq!(speaker_ids(&db, id).await[2].as_deref(), Some("added_2"));
}

#[tokio::test]
async fn someone_added_with_no_lines_left_takes_their_name_with_them() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    speakers::rename(db.pool(), id, "speaker_0", "Axel")
        .await
        .unwrap();
    go(&db, id, &[2], new("Anna")).await.unwrap();
    go(&db, id, &[2], MoveTarget::Detected).await.unwrap();
    let left = speakers::mappings(db.pool(), id).await.unwrap();
    assert_eq!(left.into_keys().collect::<Vec<_>>(), ["speaker_0"]);

    // A detected speaker keeps theirs: their lines can still be put back.
    go(&db, id, &[0, 2], to("speaker_1")).await.unwrap();
    go(&db, id, &[0, 2], MoveTarget::Detected).await.unwrap();
    assert_eq!(names(&db, id).await[0], Some("Axel".into()));
}

#[tokio::test]
async fn search_finds_a_moved_line_under_its_new_speaker_only() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    speakers::rename(db.pool(), id, "speaker_0", "Axel")
        .await
        .unwrap();
    go(&db, id, &[2], new("Anna")).await.unwrap();
    let hits = notes::search(db.pool(), "anna numbers", 10).await.unwrap();
    let row = hits[0].transcript_row.as_ref().unwrap();
    assert_eq!((row.index, row.speaker.as_deref()), (2, Some("Anna")));
    assert!(notes::search(db.pool(), "axel numbers", 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn nothing_is_written_when_a_line_is_not_as_it_was_shown() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    let good = shown(&db, id, &[0, 2]).await;
    let mut reworded = good.clone();
    reworded[1].text = "Something else.".into();
    let mut relabelled = good.clone();
    relabelled[1].speaker_id = Some("speaker_1".into());
    let mut missing = good.clone();
    missing[1].index = 9;
    for lines in [reworded, relabelled, missing] {
        assert_eq!(
            move_lines(db.pool(), id, &lines, &new("Anna"))
                .await
                .unwrap_err()
                .to_string(),
            CHANGED
        );
    }
    for target in [to("speaker_7"), to(" "), new("  "), new(&"a".repeat(257))] {
        assert!(move_lines(db.pool(), id, &good, &target).await.is_err());
    }
    assert!(move_lines(db.pool(), id, &[], &new("Anna")).await.is_err());
    assert!(move_lines(db.pool(), id + 1, &good, &new("Anna"))
        .await
        .is_err());
    assert_eq!(stored(&db, id).await, LABELLED);
    assert!(speakers::mappings(db.pool(), id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_note_in_trash_is_not_changed() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    let lines = shown(&db, id, &[2]).await;
    assert!(crate::trash::trash(db.pool(), id).await.unwrap());
    assert!(move_lines(db.pool(), id, &lines, &new("Anna"))
        .await
        .unwrap_err()
        .to_string()
        .contains("Trash"));
    assert!(speakers::mappings(db.pool(), id).await.unwrap().is_empty());
}

#[tokio::test]
async fn lines_wait_for_speaker_labels_that_are_being_added() {
    let db = Db::open_in_memory().await.unwrap();
    let id = notes::create_with_voices(
        db.pool(),
        &NewNote {
            title: "Meeting".into(),
            note_type: Some("meeting".into()),
            transcript: Some(LABELLED.into()),
            ..Default::default()
        },
        Some(("meeting.wav", 6.0)),
        &crate::known_voices::Analysis::default(),
        Some(Request {
            recognize: false,
            delete_recording: false,
        }),
    )
    .await
    .unwrap();
    let refused = go(&db, id, &[2], new("Anna")).await.unwrap_err();
    assert!(refused.contains("speaker labels"), "{refused}");
    let job = crate::speaker_labels::claim(db.pool())
        .await
        .unwrap()
        .unwrap();
    assert!(go(&db, id, &[2], new("Anna")).await.is_err());
    assert_eq!(stored(&db, id).await, LABELLED);

    crate::speaker_labels::dismiss(db.pool(), job.note_id)
        .await
        .unwrap();
    go(&db, id, &[2], new("Anna")).await.unwrap();
}

#[tokio::test]
async fn lines_wait_for_the_transcript_that_replaces_them() {
    let db = Db::open_in_memory().await.unwrap();
    let id = crate::provisional::create(
        db.pool(),
        &NewNote {
            title: "Meeting".into(),
            transcript: Some(LABELLED.into()),
            ..Default::default()
        },
        "meeting.wav",
    )
    .await
    .unwrap();
    assert!(go(&db, id, &[2], new("Anna")).await.is_err());
    assert_eq!(stored(&db, id).await, LABELLED);
    assert!(speakers::mappings(db.pool(), id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_finished_summary_goes_out_of_date_and_a_queued_one_reads_the_correction() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    let settings = summary::SummarySettings {
        enabled: true,
        provider: "local".into(),
        model: "fixture".into(),
        ..Default::default()
    };
    summary::enqueue(db.pool(), id, &settings, 0, false, false)
        .await
        .unwrap();
    go(&db, id, &[2], to("speaker_1")).await.unwrap();
    let job = summary::claim(db.pool()).await.unwrap().unwrap();
    assert_eq!(job.source_transcript, stored(&db, id).await);
    assert!(summary::active(db.pool(), &job).await.unwrap());
    summary::finish(db.pool(), &job, "A summary", &[], &[], "en")
        .await
        .unwrap();
    assert!(!summary::state(db.pool(), id).await.unwrap().outdated);

    go(&db, id, &[0], to("speaker_1")).await.unwrap();
    let after = summary::state(db.pool(), id).await.unwrap();
    assert!(after.outdated);
    assert_eq!(after.content.as_deref(), Some("A summary"));
    // Put back, the transcript is the one it was made from.
    go(&db, id, &[0], MoveTarget::Detected).await.unwrap();
    assert!(!summary::state(db.pool(), id).await.unwrap().outdated);
}

#[tokio::test]
async fn a_voice_is_not_learnt_from_a_speaker_whose_lines_were_moved() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    let mut conn = db.pool().acquire().await.unwrap();
    for speaker in ["speaker_0", "speaker_1"] {
        assert!(!touched(&mut conn, id, speaker).await.unwrap());
    }
    drop(conn);
    go(&db, id, &[2], to("speaker_1")).await.unwrap();
    let mut conn = db.pool().acquire().await.unwrap();
    for (speaker, expected) in [
        ("speaker_0", true),
        ("speaker_1", true),
        ("speaker_2", false),
    ] {
        assert_eq!(touched(&mut conn, id, speaker).await.unwrap(), expected);
    }
}

#[test]
fn a_detected_field_this_did_not_write_costs_the_correction_not_the_transcript() {
    for other in ["true", "\"speaker_0\"", "[1]", "null"] {
        let raw = format!(r#"[{{"text":"Hello","speaker":"speaker_0","detected":{other}}}]"#);
        let segments = transcript::parse_stored(Some(&raw)).unwrap();
        assert!(segments[0].detected.is_none());
        assert_eq!(segments[0].speaker.as_deref(), Some("speaker_0"));
    }
}

#[tokio::test]
async fn a_move_cannot_make_a_readable_transcript_too_large_to_open() {
    let db = Db::open_in_memory().await.unwrap();
    let mut row =
        serde_json::json!({"speaker":"speaker_0", "text":"Hello", "timestamp":1, "extra":""});
    let padding = crate::transcript_page::PAGE_BYTES - 16 - row.to_string().len();
    row["extra"] = serde_json::Value::String("x".repeat(padding));
    let before = format!("[{row}]");
    let id = meeting(&db, &before).await;
    let mut viewer = crate::transcript_page::PendingPages::default();
    viewer.read(db.pool(), id, None).await.unwrap();
    let moved = go(&db, id, &[0], new("Bo")).await;
    let after = stored(&db, id).await;
    let read = viewer.read(db.pool(), id, None).await;
    assert!(
        read.is_ok(),
        "move: {moved:?}, before: {}, after: {}, read: {read:?}",
        before.len(),
        after.len()
    );
    assert!(moved.is_err());
    assert!(after == before);
    assert!(speakers::mappings(db.pool(), id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_pending_replacement_cannot_overwrite_a_speaker_move() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    sqlx::query("INSERT INTO note_recognition_jobs(note_id,operation,storage_key,model,language,delete_after,stage,candidate,audio_hash) VALUES(?,'candidate','sample.wav','local','sv',0,'ready','[]','abc')")
        .bind(id).execute(db.pool()).await.unwrap();
    go(&db, id, &[2], to("speaker_1")).await.unwrap();
    let state: (String, String, bool) = sqlx::query_as("SELECT stage,reason,candidate IS NULL AND audio_hash IS NULL FROM note_recognition_jobs WHERE note_id=?")
        .bind(id).fetch_one(db.pool()).await.unwrap();
    assert_eq!(state, ("failed".into(), "changed".into(), true));
    assert_eq!(speaker_ids(&db, id).await[2].as_deref(), Some("speaker_1"));
}

#[tokio::test]
async fn a_pending_summary_uses_the_new_name_and_an_older_result_is_rejected() {
    let db = Db::open_in_memory().await.unwrap();
    let id = meeting(&db, LABELLED).await;
    let settings = summary::SummarySettings {
        enabled: true,
        provider: "local".into(),
        model: "fixture".into(),
        ..Default::default()
    };
    summary::enqueue(db.pool(), id, &settings, 0, false, false)
        .await
        .unwrap();
    go(&db, id, &[2], new("Bo")).await.unwrap();
    let job = summary::claim(db.pool()).await.unwrap().unwrap();
    assert!(job
        .source_speakers
        .as_deref()
        .is_some_and(|s| s.contains("Bo")));
    assert!(summary::active(db.pool(), &job).await.unwrap());
    go(&db, id, &[2], MoveTarget::Detected).await.unwrap();
    assert!(!summary::active(db.pool(), &job).await.unwrap());
    assert!(summary::finish(db.pool(), &job, "Stale", &[], &[], "sv")
        .await
        .is_err());
    assert!(summary::state(db.pool(), id)
        .await
        .unwrap()
        .content
        .is_none());
}
