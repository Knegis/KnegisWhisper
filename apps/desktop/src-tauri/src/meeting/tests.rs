use super::*;

/* ------------------------------------------------- the live local view */

#[test]
fn the_live_local_view_searches_each_window_for_speech_when_it_can() {
    // KNEG-410. Without it, every silent window of a meeting is a whisper
    // request for nothing.
    let policy = NetworkPolicy::new().unwrap();
    let (events, _receiver) = kw_meeting_core::live::channel();
    let server = || kw_transcription_core::local::WhisperServer::new(policy.clone(), 8178, None);
    let finder: Arc<dyn kw_transcription_core::speech::FindSpeech> =
        Arc::new(kw_transcription_core::speech::SpeechFinder::new(
            "vad.exe".into(),
            "silero.bin".into(),
            kw_audio_core::vad::VadConfig::default(),
            "scratch".into(),
        ));
    assert!(local_window_provider(server(), events.clone(), Some(finder)).searches_for_speech());
    // Without the tools, every window is sent, as before.
    assert!(!local_window_provider(server(), events, None).searches_for_speech());
}

/* ----------------------------------------------- session interleavings */

#[test]
fn notification_window_has_something_to_say_except_when_idle_without_an_offer() {
    let cases = [
        (SessionPhase::Idle, false, false),
        (SessionPhase::Idle, true, true),
        (SessionPhase::Starting, false, true),
        (SessionPhase::Starting, true, true),
        (SessionPhase::Recording, false, true),
        (SessionPhase::Recording, true, true),
        (SessionPhase::Finishing, false, true),
        (SessionPhase::Finishing, true, true),
    ];

    for (phase, offer_outstanding, expected) in cases {
        assert_eq!(
            window_has_something_to_say(phase, offer_outstanding),
            expected
        );
    }

    // Idle with no offer is the sole state in which the window is empty.
    assert!(!window_has_something_to_say(SessionPhase::Idle, false));
    assert!(window_has_something_to_say(SessionPhase::Idle, true));
    for phase in [
        SessionPhase::Starting,
        SessionPhase::Recording,
        SessionPhase::Finishing,
    ] {
        assert!(window_has_something_to_say(phase, false));
        assert!(window_has_something_to_say(phase, true));
    }
}

/* --------------------------------------- the transcript ending mid-meeting */

/// The four strings the frontend compares against, asserted here because a
/// renamed variant is a silent no-match over there rather than a type error.
#[test]
fn the_states_serialise_as_the_frontend_reads_them() {
    assert_eq!(
        serde_json::to_value(MeetingState::RecordingWithoutTranscript).unwrap(),
        "recording-without-transcript"
    );
    assert_eq!(
        serde_json::to_value(MeetingState::Finishing).unwrap(),
        "finishing"
    );
    let outcome = MeetingOutcome::Saved {
        note_id: 7,
        duration_seconds: 61.0,
        recording_path: "C:/x.wav".to_owned(),
        recording_attached: false,
        recovery_completes_note: true,
        gaps: 2,
        reconnects: 1,
        transcript_is_partials: true,
        language_notice: None,
        folder_missing: true,
        recording_removal: Some(RecordingRemoval::DeleteFailed),
        recording_removal_error: Some("could not delete C:/x.wav".to_owned()),
        speaker_labels_pending: true,
        unwritten_seconds: 2.5,
    };
    let json = serde_json::to_value(&outcome).unwrap();
    assert_eq!(json["speakerLabelsPending"], true);
    assert_eq!(json["unwrittenSeconds"], 2.5);
    assert_eq!(json["outcome"], "saved");
    assert_eq!(json["noteId"], 7);
    assert_eq!(json["recordingAttached"], false);
    assert_eq!(json["recoveryCompletesNote"], true);
    assert_eq!(json["gaps"], 2);
    assert_eq!(json["reconnects"], 1);
    assert_eq!(json["transcriptIsPartials"], true);
    assert_eq!(json["folderMissing"], true);
    assert_eq!(json["recordingRemoval"], "delete-failed");
    assert_eq!(json["recordingRemovalError"], "could not delete C:/x.wav");
    for (removal, wire) in [
        (RecordingRemoval::Deleted, "deleted"),
        (RecordingRemoval::KeptIncomplete, "kept-incomplete"),
        (RecordingRemoval::DeleteFailed, "delete-failed"),
    ] {
        assert_eq!(serde_json::to_value(removal).unwrap(), wire);
    }
    assert_eq!(
        serde_json::to_value(MeetingPlan {
            title: Some("Board review".into()),
            folder_id: Some(3),
            delete_recording: true,
            live_provider_id: Some("openai-realtime".into()),
            calendar: None,
        })
        .unwrap(),
        serde_json::json!({"title": "Board review", "folderId": 3, "deleteRecording": true, "liveProviderId": "openai-realtime", "calendar": null})
    );
    let cancelled = serde_json::to_value(MeetingOutcome::Cancelled { note_id: Some(9) }).unwrap();
    assert_eq!(
        cancelled,
        serde_json::json!({"outcome": "cancelled", "noteId": 9})
    );
    let cancelled_without_note =
        serde_json::to_value(MeetingOutcome::Cancelled { note_id: None }).unwrap();
    assert_eq!(
        cancelled_without_note,
        serde_json::json!({"outcome": "cancelled", "noteId": null})
    );

    let quiet = MeetingOutcome::NothingTranscribed {
        recording_path: "C:/quiet.wav".to_owned(),
        mic: Delivered::Silence,
        system: Delivered::Nothing,
        reconnects: 2,
    };
    let json = serde_json::to_value(&quiet).unwrap();
    assert_eq!(json["outcome"], "nothing-transcribed");
    assert_eq!(json["reconnects"], 2);
}

#[test]
fn typed_notes_become_the_body_even_without_a_transcript() {
    let note = compose_note("Meeting".into(), "typed\n", &[], "No transcript", 1.0, None).unwrap();
    assert_eq!(note.content, "typed");
    assert!(note.transcript.is_none());
}

#[test]
fn an_empty_meeting_produces_no_note() {
    assert!(compose_note("Meeting".into(), "  ", &[], "", 0.0, None).is_none());
}

#[test]
fn a_transcript_only_meeting_keeps_an_empty_body_and_a_transcript() {
    let segments = [segment("hello", 0.0, None)];
    let note = compose_note("Meeting".into(), "", &segments, "", 1.0, None).unwrap();
    assert_eq!(note.content, "");
    assert!(note.transcript.is_some());
}

/// What the note says of a transcript made on this computer.
const ON_THIS_COMPUTER: &str =
    r#"{"provider":"local","name":"this computer","onThisComputer":true}"#;

#[test]
fn a_transcript_says_where_it_was_made_and_typed_notes_alone_do_not() {
    // KNEG-368. Where it was made belongs to the transcript: a note of
    // typed notes alone has none, so it says nothing.
    let by = crate::transcribed_by::route("local").unwrap();
    let segments = [segment("hello", 0.0, None)];
    let note = compose_note("Meeting".into(), "", &segments, "", 1.0, Some(&by)).unwrap();
    assert_eq!(note.transcribed_by.as_deref(), Some(ON_THIS_COMPUTER));
    let typed = compose_note("Meeting".into(), "typed", &[], "", 1.0, Some(&by)).unwrap();
    assert_eq!(typed.transcribed_by, None);
}

/* ------------------------------------------- the name and folder (KNEG-365) */

fn at(hour: u32, minute: u32) -> chrono::DateTime<chrono::Local> {
    use chrono::TimeZone as _;
    chrono::Local
        .with_ymd_and_hms(2026, 10, 8, hour, minute, 0)
        .single()
        .unwrap()
}

#[test]
fn a_named_meeting_is_saved_under_its_name_tidied() {
    let started = at(9, 30);
    assert_eq!(note_title(Some("Board review"), started), "Board review");
    assert_eq!(
        note_title(Some("  Board review \n"), started),
        "Board review"
    );
    // A name pasted with line breaks is one line, as a title is.
    assert_eq!(
        note_title(Some("Board review\r\n  Q4 \n\nbudget"), started),
        "Board review Q4 budget"
    );
    // Capped at 200 characters, counted as characters, not bytes.
    let long = "é".repeat(250);
    assert_eq!(note_title(Some(&long), started), "é".repeat(200));
    let padded = format!("{} tail", "a".repeat(199));
    assert_eq!(note_title(Some(&padded), started), "a".repeat(199));
}

#[test]
fn an_unnamed_meeting_is_named_for_when_it_started() {
    // When it started, not when it was saved: a meeting stopped after
    // midnight is still the one that began the evening before.
    let started = at(23, 5);
    assert_eq!(note_title(None, started), "Meeting — 2026-10-08 23:05");
    assert_eq!(
        note_title(Some("   "), started),
        "Meeting — 2026-10-08 23:05"
    );
    assert_eq!(
        note_title(Some("\r\n"), started),
        "Meeting — 2026-10-08 23:05"
    );
}

#[test]
fn a_discarded_meetings_notes_keep_its_name_or_say_they_are_notes() {
    let started = at(9, 30);
    assert_eq!(notes_only_title(Some(" Standup "), started), "Standup");
    assert_eq!(
        notes_only_title(None, started),
        "Meeting notes — 2026-10-08 09:30"
    );
}

#[test]
fn a_recordings_start_is_read_from_its_name_in_utc() {
    use chrono::TimeZone as _;
    let expected = chrono::Utc
        .with_ymd_and_hms(2026, 10, 8, 7, 30, 0)
        .single()
        .unwrap()
        .with_timezone(&chrono::Local);
    assert_eq!(
        recording_started_at("20261008-073000-3f2a9c1e.wav"),
        Some(expected)
    );
    // Names from before the UUID was added.
    assert_eq!(recording_started_at("20261008-073000.wav"), Some(expected));
    assert_eq!(recording_started_at("orphan.wav"), None);
    assert_eq!(recording_started_at("20261340-073000-x.wav"), None);
    assert_eq!(recording_started_at("2026"), None);
}

#[test]
fn a_recordings_name_and_its_start_are_one_instant() {
    // One second before a minute turns: taken twice, the file name and
    // the start could fall either side of it, and a Stop note and a
    // recovered note would be named a minute apart.
    use chrono::TimeZone as _;
    let now = chrono::Utc
        .with_ymd_and_hms(2026, 10, 8, 7, 59, 59)
        .single()
        .unwrap()
        + chrono::Duration::milliseconds(999);
    let dir = std::path::Path::new("meetings");
    let (path, started_at) = recording_start(dir, now, uuid::Uuid::nil());
    assert_eq!(
        path,
        dir.join("20261008-075959-00000000-0000-0000-0000-000000000000.wav")
    );
    assert_eq!(started_at, now.with_timezone(&chrono::Local));
    let key = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        recording_started_at(key).map(|recovered| note_title(None, recovered)),
        Some(note_title(None, started_at))
    );
}

fn typed(content: &str) -> kw_notes_core::notes::NewNote {
    kw_notes_core::notes::NewNote {
        title: "Board review".into(),
        content: content.into(),
        note_type: Some("meeting".into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_meeting_is_saved_into_the_folder_it_chose() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Board")
        .await
        .unwrap();
    let chosen = MeetingPlan {
        title: None,
        folder_id: Some(folder),
        ..MeetingPlan::default()
    };
    let (id, missing) = create_meeting_note(&db, typed("a"), &chosen, None)
        .await
        .unwrap();
    assert!(!missing);
    let note = kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.folder_id, Some(folder));

    let (id, missing) = create_meeting_note(&db, typed("b"), &MeetingPlan::default(), None)
        .await
        .unwrap();
    assert!(!missing, "no folder chosen is not a folder missing");
    let note = kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.folder_id, None);
}

#[tokio::test]
async fn a_meeting_whose_folder_was_deleted_is_saved_with_no_folder_and_says_so() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Temporary")
        .await
        .unwrap();
    assert!(kw_notes_core::notes::delete_folder(db.pool(), folder)
        .await
        .unwrap());
    let chosen = MeetingPlan {
        title: None,
        folder_id: Some(folder),
        ..MeetingPlan::default()
    };
    let (id, missing) = create_meeting_note(&db, typed("kept"), &chosen, None)
        .await
        .unwrap();
    assert!(missing);
    let note = kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.folder_id, None);
    assert_eq!(note.content, "kept");
}

#[tokio::test]
async fn a_folder_deleted_between_the_lookup_and_the_save_still_saves_the_note() {
    // The race the lookup cannot close: the folder goes after it was
    // found and before the note is written, and the foreign key refuses
    // the insert. A trigger deletes it at exactly that moment.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Racing")
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER folder_goes BEFORE INSERT ON notes WHEN NEW.folder_id IS NOT NULL \
         BEGIN DELETE FROM folders WHERE id = NEW.folder_id; END",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let chosen = MeetingPlan {
        title: None,
        folder_id: Some(folder),
        ..MeetingPlan::default()
    };
    let (id, missing) = create_meeting_note(&db, typed("kept"), &chosen, None)
        .await
        .unwrap();
    assert!(missing);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pragma_foreign_key_check")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        0,
        "no dangling folder id may survive the retry"
    );
    let note = kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.folder_id, None);
    assert_eq!(
        kw_notes_core::notes::list(db.pool(), None, None, 10)
            .await
            .unwrap()
            .len(),
        1,
        "the refused insert left no note behind"
    );
}

/// A recording in `dir` named as `start_live` names one, with typed notes
/// beside it.
fn interrupted(dir: &std::path::Path) -> (std::path::PathBuf, &'static str) {
    let key = "20261008-073000-3f2a9c1e.wav";
    let wav = dir.join(key);
    std::fs::write(&wav, b"audio").unwrap();
    std::fs::write(draft::sidecar_path(&wav), b"typed").unwrap();
    (wav, key)
}

#[tokio::test]
async fn a_recovered_meeting_takes_its_name_and_folder_from_the_plan_beside_it() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Board")
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(
        &wav,
        &MeetingPlan {
            title: Some("Board review".into()),
            folder_id: Some(folder),
            ..MeetingPlan::default()
        },
    )
    .unwrap();

    let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
        .await
        .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        folder_missing,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert!(!folder_missing);
    let note = kw_notes_core::notes::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.title, "Board review");
    assert_eq!(note.folder_id, Some(folder));
    assert_eq!(note.content, "typed");
    let attached = kw_notes_core::recordings::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attached.storage_key, key);
    assert!(!draft::sidecar_path(&wav).exists());
    assert!(!draft::plan_path(&wav).exists());
    assert!(wav.exists());
}

#[tokio::test]
async fn a_recovered_meeting_with_no_plan_is_named_for_when_it_started() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());

    let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
        .await
        .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        folder_missing,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert!(!folder_missing);
    let note = kw_notes_core::notes::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        note.title,
        note_title(None, recording_started_at(key).unwrap())
    );
    assert_eq!(note.folder_id, None);
}

#[tokio::test]
async fn a_recovered_meeting_whose_folder_was_deleted_says_so() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Gone")
        .await
        .unwrap();
    assert!(kw_notes_core::notes::delete_folder(db.pool(), folder)
        .await
        .unwrap());
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(
        &wav,
        &MeetingPlan {
            title: Some("Board review".into()),
            folder_id: Some(folder),
            ..MeetingPlan::default()
        },
    )
    .unwrap();

    let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
        .await
        .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        folder_missing,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert!(folder_missing);
    let note = kw_notes_core::notes::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.title, "Board review");
    assert_eq!(note.folder_id, None);
}

/* ------------------------------ deleting the recording once saved (KNEG-409) */

#[tokio::test]
async fn unreadable_retention_prevents_a_meeting_plan() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    kw_storage::settings::set(db.pool(), DELETE_RECORDINGS_KEY, &"unknown")
        .await
        .unwrap();
    assert!(plan_at_start(
        &db,
        MeetingPlan::default(),
        "fixture",
        CalendarLinkChoice::None
    )
    .await
    .is_err());
    db.pool().close().await;
    assert!(delete_recordings(&db).await.is_err());
}

async fn deleting(db: &kw_storage::Db, on: bool) {
    kw_storage::settings::set(db.pool(), DELETE_RECORDINGS_KEY, &on)
        .await
        .unwrap();
}

fn told(delete_recording: bool) -> MeetingPlan {
    MeetingPlan {
        title: Some("Board review".into()),
        delete_recording,
        ..MeetingPlan::default()
    }
}

fn transcribed() -> kw_notes_core::notes::NewNote {
    kw_notes_core::notes::NewNote {
        transcript: Some(r#"[{"text":"hello","timestamp":0.0}]"#.into()),
        recording_details: Some("Recording sources: microphone.".into()),
        ..typed("typed")
    }
}

/// A stopped meeting's recording, named as `start_live` names one, with
/// the typed notes and the plan beside it.
fn stopped(dir: &std::path::Path, plan: &MeetingPlan) -> std::path::PathBuf {
    let (wav, _) = interrupted(dir);
    draft::write_plan(&wav, plan).unwrap();
    wav
}

async fn note_details(db: &kw_storage::Db, id: i64) -> Option<String> {
    kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap()
        .recording_details
}

#[tokio::test]
async fn the_plan_takes_the_delete_choice_from_the_setting_at_start() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    // Off until somebody turns it on, and a caller cannot ask past it.
    let asked = MeetingPlan {
        title: Some("  Board review \n".into()),
        folder_id: Some(3),
        delete_recording: true,
        live_provider_id: Some("fake-provider".into()),
        calendar: None,
    };
    assert_eq!(
        plan_at_start(&db, asked, "openai-realtime", CalendarLinkChoice::Auto)
            .await
            .unwrap()
            .plan,
        MeetingPlan {
            title: Some("Board review".into()),
            folder_id: Some(3),
            delete_recording: false,
            live_provider_id: Some("openai-realtime".into()),
            calendar: None,
        }
    );

    deleting(&db, true).await;
    let plan = plan_at_start(
        &db,
        MeetingPlan::default(),
        "local-streaming",
        CalendarLinkChoice::Auto,
    )
    .await
    .unwrap()
    .plan;
    assert!(plan.delete_recording);
    // Turned off while the meeting runs: the session's plan and the one
    // beside its recording are what Stop and recovery read, not the
    // setting, so this meeting still deletes and the next one won't.
    deleting(&db, false).await;
    let dir = tempfile::tempdir().unwrap();
    let wav = stopped(dir.path(), &plan);
    assert_eq!(
        draft::read_plan(&wav).map(|p| p.delete_recording),
        Some(true)
    );
    assert!(
        !plan_at_start(
            &db,
            MeetingPlan::default(),
            "local-streaming",
            CalendarLinkChoice::Auto
        )
        .await
        .unwrap()
        .plan
        .delete_recording
    );

    let saved = save_stopped(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(plan.delete_recording, true, false),
    )
    .await
    .unwrap();
    assert_eq!(saved.recording_removal, Some(RecordingRemoval::Deleted));
    assert!(!wav.exists());
}

#[tokio::test]
async fn a_stopped_meeting_saved_with_its_whole_transcript_deletes_its_recording() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = told(true);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(true, true, false),
    )
    .await
    .unwrap();

    assert!(saved.recording_attached);
    assert_eq!(saved.recording_removal, Some(RecordingRemoval::Deleted));
    assert_eq!(saved.recording_removal_error, None);
    assert!(!wav.exists());
    assert!(!draft::sidecar_path(&wav).exists());
    assert!(!draft::plan_path(&wav).exists());
    assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        note_details(&db, saved.note_id).await.as_deref(),
        Some("Recording sources: microphone.")
    );
    assert_eq!(
        kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
            .await
            .unwrap()
            .unwrap()
            .status,
        "deleted"
    );
    // Nothing is left to offer under Interrupted.
    assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_stopped_meeting_whose_transcript_may_be_incomplete_keeps_its_recording() {
    for (transcribed_whole, from_partials) in [(true, true), (false, false)] {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);
        let note = if transcribed_whole {
            transcribed()
        } else {
            typed("only typed")
        };

        let saved = save_stopped(
            &db,
            note,
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, transcribed_whole, from_partials),
        )
        .await
        .unwrap();

        assert_eq!(
            saved.recording_removal,
            Some(if transcribed_whole {
                RecordingRemoval::KeptIncomplete
            } else {
                RecordingRemoval::KeptUntranscribed
            })
        );
        assert!(wav.exists());
        let attached = kw_notes_core::recordings::get(db.pool(), saved.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attached.storage_key, "20261008-073000-3f2a9c1e.wav");
        assert!(!draft::plan_path(&wav).exists());
        assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_stopped_meeting_not_asked_to_delete_keeps_its_recording() {
    // The setting is on now, but the meeting was started with it off.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    deleting(&db, true).await;
    let dir = tempfile::tempdir().unwrap();
    let plan = told(false);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(plan.delete_recording, true, false),
    )
    .await
    .unwrap();

    assert_eq!(saved.recording_removal, None);
    assert!(wav.exists());
    assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
        .await
        .unwrap()
        .is_some());
    assert_eq!(
        note_details(&db, saved.note_id).await.as_deref(),
        Some("Recording sources: microphone.")
    );
}

async fn speaker_job(db: &kw_storage::Db, note_id: i64) -> Option<String> {
    kw_notes_core::speaker_labels::state(db.pool(), note_id)
        .await
        .unwrap()
        .map(|state| state.status)
}

async fn summaries_on(db: &kw_storage::Db) {
    kw_storage::settings::set(
        db.pool(),
        crate::summaries::SUMMARY_SETTINGS_KEY,
        &kw_notes_core::summary::SummarySettings {
            enabled: true,
            provider: "local".into(),
            model: "fixture".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

async fn summary_jobs(db: &kw_storage::Db) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM note_summary_jobs")
        .fetch_one(db.pool())
        .await
        .unwrap()
}

fn running_transcript() -> MeetingTranscript {
    MeetingTranscript {
        events: vec![
            TranscriptEvent {
                text: " live words ".into(),
                timestamp: 3.0,
                source: AudioSource::System,
                speaker: Some("speaker-1".into()),
                is_final: false,
            },
            TranscriptEvent {
                text: "  ".into(),
                timestamp: 4.0,
                source: AudioSource::Mic,
                speaker: None,
                is_final: false,
            },
        ],
        ..Default::default()
    }
}

async fn provisional_fixture(
    db: &Db,
    directory: &std::path::Path,
    typed: &str,
) -> (SaveAs, Finished, Provisional) {
    let save = save_as(false, typed);
    let mut finished = finished();
    finished.path = stopped(directory, &save.plan);
    draft::mark_unfinished(&finished.path);
    let provisional = save_provisional(
        db,
        &save,
        &finished,
        &running_transcript(),
        "deepgram-realtime",
    )
    .await
    .unwrap();
    (save, finished, provisional)
}

#[tokio::test]
async fn live_speaker_names_stay_on_their_own_source_from_stop_through_fallback() {
    use kw_notes_core::speakers;
    use kw_notes_core::transcript::{self, Format, NoteMeta, SpeakerLabels};

    let db = Db::open_in_memory().await.unwrap();
    for (provider, id) in [("deepgram-realtime", "0"), ("assemblyai-realtime", "A")] {
        let mut live = running_transcript();
        live.events[0].is_final = true;
        live.events[0].text = "remote words".into();
        live.events[1].text = "local words".into();
        for event in &mut live.events {
            event.speaker = Some(id.into());
        }
        let note = compose_provisional(&save_as(false, ""), &finished(), &live, provider).unwrap();
        let initial = transcript::parse_stored(note.transcript.as_deref()).unwrap();
        let mic = format!("mic:{id}");
        let system = format!("system:{id}");
        assert_eq!(initial[0].addressable_speaker(), Some(system.as_str()));
        assert_eq!(initial[1].addressable_speaker(), Some(mic.as_str()));

        let note_id = kw_notes_core::notes::create(db.pool(), &note)
            .await
            .unwrap();
        // A legacy mapping with no source cannot safely name either stream.
        assert!(speakers::rename(db.pool(), note_id, id, "Ambiguous")
            .await
            .unwrap());
        assert!(speakers::rename(db.pool(), note_id, &mic, "Alice")
            .await
            .unwrap());
        let names = speakers::mappings(db.pool(), note_id).await.unwrap();
        let meta = NoteMeta::default();
        let labels = SpeakerLabels::default();
        for pass in [Ok((Vec::new(), None)), Err("unavailable".to_owned())] {
            let saved =
                select_transcript(provider, &live, None, true, std::future::ready(pass)).await;
            assert!(saved.from_partials);
            assert_eq!(saved.segments, initial);
            let rows = transcript::rows(&saved.segments, &meta, &names, &labels);
            assert_eq!(rows[0].speaker.as_deref(), Some(system.as_str()));
            assert_eq!(rows[1].speaker.as_deref(), Some("Alice"));
            assert_eq!(transcript::merge(&saved.segments).len(), 2);
            let export = transcript::export(Format::Txt, &meta, &saved.segments, &names, &labels);
            assert!(export.contains(&format!("{system}:\nremote words")));
            assert!(export.contains("Alice:\nlocal words"));
            assert!(!export.contains("Ambiguous"));
        }

        let mut whole = notes::segment("whole recording", 3.0, None);
        whole.speaker = Some("speaker_1".into());
        whole.detected = Some(transcript::Attribution {
            speaker: Some("speaker_0".into()),
            ..Default::default()
        });
        let saved = select_transcript(provider, &live, None, true, async {
            Ok((vec![whole.clone()], None))
        })
        .await;
        assert_eq!(saved.segments, [whole]);
    }
}

#[tokio::test]
async fn a_provisional_note_keeps_typed_notes_and_the_live_providers_text_before_the_whole_pass() {
    let db = Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    let directory = tempfile::tempdir().unwrap();
    let (save, finished, provisional) =
        provisional_fixture(&db, directory.path(), "typed notes").await;
    let note = kw_notes_core::notes::get(db.pool(), provisional.note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.content, save.notes);
    assert_eq!(note.title, save.title);
    assert_eq!(note.audio_duration_seconds, Some(12.0));
    let segments: Vec<kw_notes_core::transcript::Segment> =
        serde_json::from_str(note.transcript.as_deref().unwrap()).unwrap();
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].text, "live words");
    assert_eq!(segments[0].timestamp, Some(3.0));
    assert_eq!(segments[0].source.as_deref(), Some("system"));
    assert_eq!(segments[0].speaker.as_deref(), Some("system:speaker-1"));
    let made_by: kw_notes_core::TranscribedBy =
        serde_json::from_str(note.transcribed_by.as_deref().unwrap()).unwrap();
    assert_eq!(made_by.provider, "deepgram-realtime");
    assert!(!made_by.on_this_computer);
    assert!(note.recording_details.unwrap().starts_with(
        "(Saved when the meeting was stopped, before the whole recording had been transcribed."
    ));
    assert_eq!(summary_jobs(&db).await, 0);
    assert_eq!(speaker_job(&db, provisional.note_id).await, None);
    assert!(
        kw_notes_core::recordings::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .is_none()
    );
    let listed = recovery::scan(&db, directory.path()).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].note_id, Some(provisional.note_id));
    assert!(listed[0].unfinished);
    assert_eq!(listed[0].storage_key, provisional.storage_key);
    assert!(draft::sidecar_path(&finished.path).exists());
    assert!(draft::plan_path(&finished.path).exists());
}

#[tokio::test]
async fn completing_a_stopped_note_preserves_edits_and_then_attaches_and_queues_speakers() {
    let db = Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    let directory = tempfile::tempdir().unwrap();
    let (save, finished, provisional) =
        provisional_fixture(&db, directory.path(), "typed notes").await;
    sqlx::query("UPDATE notes SET content='Edited during the whole pass' WHERE id=?")
        .bind(provisional.note_id)
        .execute(db.pool())
        .await
        .unwrap();
    let saved = chosen(true, false, false);
    let (note, removal) = compose_stopped(
        &save,
        &finished,
        &saved,
        0,
        None,
        transcribed_by("deepgram-realtime", &saved).as_ref(),
    )
    .unwrap();
    let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.note_id, provisional.note_id);
    assert!(stopped.recording_attached);
    assert!(stopped.speaker_labels_pending);
    let completed = kw_notes_core::notes::get(db.pool(), stopped.note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.content, "Edited during the whole pass");
    assert_eq!(completed.transcript, note.transcript);
    assert_eq!(completed.transcribed_by, note.transcribed_by);
    assert!(kw_notes_core::provisional::pending(db.pool())
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        speaker_job(&db, stopped.note_id).await.as_deref(),
        Some("queued")
    );
    assert_eq!(summary_jobs(&db).await, 0);
    assert!(recovery::scan(&db, directory.path())
        .await
        .unwrap()
        .is_empty());
    assert!(!draft::sidecar_path(&finished.path).exists());
    assert!(!draft::plan_path(&finished.path).exists());
}

/// KNEG-599. Stop completed the note, dropping its claim on the recording,
/// and attached the recording in a second write. A failed attachment, or
/// the application ending between the two, left a note and a recording
/// that nothing linked, and Recover made a second note from it. Both now
/// happen in one transaction: when the attachment fails, the claim stays
/// and Recover completes the same note.
#[tokio::test]
async fn a_stopped_note_is_completed_and_attached_together_or_not_at_all() {
    let db = Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    let directory = tempfile::tempdir().unwrap();
    let (save, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
    let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
        .execute(db.pool()).await.unwrap();
    let (note, removal) =
        compose_stopped(&save, &finished, &chosen(true, false, false), 0, None, None).unwrap();

    let error = complete_stopped(&db, &provisional, &note, &finished, removal, true)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("injected attachment failure"),
        "{error}"
    );
    assert_eq!(
        kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap(),
        before,
        "the note still holds what was saved at Stop"
    );
    assert_eq!(
        kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
            .await
            .unwrap(),
        Some(provisional.note_id),
        "the claim still points Recover at this note"
    );
    let offered = recovery::scan(&db, directory.path()).await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].note_id, Some(provisional.note_id));
    assert!(draft::sidecar_path(&finished.path).exists());
    assert_eq!(summary_jobs(&db).await, 0);
    assert_eq!(speaker_job(&db, provisional.note_id).await, None);
}

#[tokio::test]
async fn completion_summarises_the_whole_transcript_once_when_labels_are_not_wanted() {
    let db = Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    let directory = tempfile::tempdir().unwrap();
    let (save, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
    let saved = chosen(true, false, false);
    let (note, removal) = compose_stopped(&save, &finished, &saved, 0, None, None).unwrap();
    let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.note_id, provisional.note_id);
    assert_eq!(summary_jobs(&db).await, 1);
    let source: String =
        sqlx::query_scalar("SELECT source_transcript FROM note_summary_jobs WHERE note_id=?")
            .bind(stopped.note_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(Some(source), note.transcript);
    assert_eq!(speaker_job(&db, stopped.note_id).await, None);
}

#[tokio::test]
async fn a_provisional_note_trashed_during_the_pass_keeps_its_identity() {
    let db = Db::open_in_memory().await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (save, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
    sqlx::query("UPDATE notes SET trashed_at=CURRENT_TIMESTAMP WHERE id=?")
        .bind(provisional.note_id)
        .execute(db.pool())
        .await
        .unwrap();
    let (note, removal) =
        compose_stopped(&save, &finished, &chosen(true, false, false), 0, None, None).unwrap();
    let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.note_id, provisional.note_id);
    assert!(stopped.recording_attached);
    assert!(kw_notes_core::provisional::pending(db.pool())
        .await
        .unwrap()
        .is_empty());
    let claims: i64 = sqlx::query_scalar("SELECT count(*) FROM meeting_provisional_notes")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(claims, 0);
}

#[tokio::test]
async fn an_empty_whole_pass_never_discards_stored_live_speech() {
    for edited in [false, true] {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (_, _, provisional) = provisional_fixture(&db, directory.path(), "").await;
        if edited {
            sqlx::query("UPDATE notes SET content='Added during the pass' WHERE id=?")
                .bind(provisional.note_id)
                .execute(db.pool())
                .await
                .unwrap();
        }
        assert!(
            !kw_notes_core::provisional::discard(db.pool(), provisional.note_id)
                .await
                .unwrap()
        );
        let listed = recovery::scan(&db, directory.path()).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].note_id, Some(provisional.note_id));
        assert!(kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .is_some());
    }
}

#[tokio::test]
async fn recovery_completes_the_claimed_note_without_overwriting_its_edited_body() {
    let db = Db::open_in_memory().await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (_, finished, provisional) =
        provisional_fixture(&db, directory.path(), "original typed notes").await;
    sqlx::query("UPDATE notes SET content='Edited before Recover' WHERE id=?")
        .bind(provisional.note_id)
        .execute(db.pool())
        .await
        .unwrap();
    let details = "Recovered after saving this meeting was interrupted. The transcript is from the whole recording, transcribed afterwards.";
    let outcome = save_recovered_labelling(
        &db,
        &finished.path,
        &provisional.storage_key,
        "old sidecar text",
        &[segment("Recovered whole", 0.0, None)],
        details,
        12.0,
        RecoveredAudio::LabelSpeakers,
        Some(provisional.note_id),
    )
    .await
    .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_attached,
        folder_missing,
        ..
    } = outcome
    else {
        panic!("expected a saved meeting")
    };
    assert_eq!(note_id, provisional.note_id);
    assert!(recording_attached);
    assert!(!folder_missing);
    let note = kw_notes_core::notes::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.content, "Edited before Recover");
    assert_eq!(note.recording_details.as_deref(), Some(details));
    assert!(note.transcript.unwrap().contains("Recovered whole"));
    assert!(kw_notes_core::recordings::get(db.pool(), note_id)
        .await
        .unwrap()
        .is_some());
    assert!(!draft::sidecar_path(&finished.path).exists());
    assert!(!draft::plan_path(&finished.path).exists());
    assert!(recovery::scan(&db, directory.path())
        .await
        .unwrap()
        .is_empty());
    assert_eq!(speaker_job(&db, note_id).await.as_deref(), Some("queued"));
}

#[tokio::test]
async fn recovery_that_cannot_attach_the_recording_leaves_the_claimed_note_and_sidecars_unchanged()
{
    let db = Db::open_in_memory().await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (_, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
    let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
        .await
        .unwrap()
        .unwrap();
    assert!(before.transcript.as_deref().unwrap().contains("live words"));
    assert!(before.recording_details.is_some());
    sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
        .execute(db.pool()).await.unwrap();

    let error = save_recovered_labelling(
        &db,
        &finished.path,
        &provisional.storage_key,
        "typed",
        &[segment("Recovered whole", 0.0, None)],
        "Recovered from the whole recording.",
        12.0,
        RecoveredAudio::Complete,
        Some(provisional.note_id),
    )
    .await
    .unwrap_err();
    assert!(error.starts_with("Could not save the recovered meeting:"));
    assert!(error.contains("injected attachment failure"));
    assert!(error.ends_with(
        ". Its note is unchanged, and the recording remains available for another attempt."
    ));
    let after = kw_notes_core::notes::get(db.pool(), provisional.note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after, before);
    assert_eq!(
        kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
            .await
            .unwrap(),
        Some(provisional.note_id)
    );
    assert!(finished.path.exists());
    assert!(draft::sidecar_path(&finished.path).exists());
    assert!(draft::plan_path(&finished.path).exists());
}

#[tokio::test]
async fn recovery_with_no_whole_transcript_leaves_the_claimed_note_and_sidecars_unchanged() {
    let db = Db::open_in_memory().await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (_, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
    let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
        .await
        .unwrap();
    let error = save_recovered_labelling(
        &db,
        &finished.path,
        &provisional.storage_key,
        "typed",
        &[],
        "unused",
        12.0,
        RecoveredAudio::Complete,
        Some(provisional.note_id),
    )
    .await
    .unwrap_err();
    assert_eq!(error, format!("The whole recording at {} could not be transcribed: no speech was transcribed. Its note is unchanged, and the recording remains available for another attempt.", finished.path.display()));
    let failed = claimed_recovery_failure(
        &finished.path,
        Some(provisional.note_id),
        &[],
        Some("transcriber failed"),
    )
    .unwrap_err();
    assert_eq!(failed, format!("The whole recording at {} could not be transcribed: transcriber failed. Its note is unchanged, and the recording remains available for another attempt.", finished.path.display()));
    assert_eq!(
        before,
        kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
    );
    assert!(draft::sidecar_path(&finished.path).exists());
    assert!(draft::plan_path(&finished.path).exists());
    assert_eq!(
        kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
            .await
            .unwrap(),
        Some(provisional.note_id)
    );
    assert_eq!(summary_jobs(&db).await, 0);
    assert_eq!(speaker_job(&db, provisional.note_id).await, None);
}

#[tokio::test]
async fn typed_only_and_failed_whole_passes_complete_the_same_note() {
    for heard in [false, true] {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed").await;
        let saved = chosen(heard, true, false);
        let (note, removal) = compose_stopped(
            &save,
            &finished,
            &saved,
            0,
            None,
            transcribed_by("deepgram-realtime", &saved).as_ref(),
        )
        .unwrap();
        let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.note_id, provisional.note_id);
        let saved_note = kw_notes_core::notes::get(db.pool(), stopped.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved_note.content, "typed");
        assert_eq!(saved_note.transcript, note.transcript);
        assert_eq!(saved_note.recording_details, note.recording_details);
        assert_eq!(saved_note.transcribed_by, note.transcribed_by);
    }
}

#[tokio::test]
async fn deleting_a_claimed_recording_keeps_its_note_and_queues_its_summary() {
    for heard in [false, true] {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let directory = tempfile::tempdir().unwrap();
        let save = save_as(false, "typed notes");
        let mut finished = finished();
        finished.path = stopped(directory.path(), &save.plan);
        let transcript = if heard {
            running_transcript()
        } else {
            MeetingTranscript::default()
        };
        let provisional = save_provisional(&db, &save, &finished, &transcript, "deepgram-realtime")
            .await
            .unwrap();
        let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap();
        recovery::delete_confirmed(
            &Default::default(),
            &db,
            directory.path(),
            std::slice::from_ref(&provisional.storage_key),
            |question| async move {
                assert!(question
                    .contains(" A note already saved from a recording stays, with what it holds."));
                assert!(!question.contains("notes typed during"));
                true
            },
        )
        .await
        .unwrap();
        assert!(!finished.path.exists());
        assert!(!draft::sidecar_path(&finished.path).exists());
        assert!(!draft::plan_path(&finished.path).exists());
        assert!(kw_notes_core::provisional::pending(db.pool())
            .await
            .unwrap()
            .is_empty());
        let note = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.content, before.content);
        assert_eq!(note.transcript, before.transcript);
        assert_eq!(note.updated_at, before.updated_at);
        assert_eq!(
            note.recording_details.as_deref(),
            Some(if heard {
                "(The recording was deleted before this meeting had finished saving, so the transcript may be the running one from during the meeting.)"
            } else {
                "(The recording was deleted before this meeting had finished saving. This note holds what was typed during the meeting.)"
            })
        );
        assert_eq!(summary_jobs(&db).await, i64::from(heard));
    }
}

#[test]
fn a_typed_only_provisional_note_says_what_it_holds_and_empty_meetings_compose_nothing() {
    let note = compose_provisional(
        &save_as(false, "typed notes"),
        &finished(),
        &MeetingTranscript::default(),
        "deepgram-realtime",
    )
    .unwrap();
    assert_eq!(note.content, "typed notes");
    assert_eq!(note.transcript, None);
    assert_eq!(note.transcribed_by, None);
    assert_eq!(note.recording_details.as_deref(), Some("(Saved when the meeting was stopped, before the recording had been transcribed. This note holds what was typed during the meeting. If this note still says so once the meeting has finished saving, the application closed first: press Recover on this recording under Meetings to add the transcript to this note.)\n\nRecording sources:\n- Microphone: delivered non-silent audio.\n- System audio: opened but delivered no audio blocks."));
    assert!(compose_provisional(
        &save_as(false, "  "),
        &finished(),
        &MeetingTranscript::default(),
        "local"
    )
    .is_none());
}

#[tokio::test]
async fn a_provisional_save_uses_the_same_folder_policy_and_leaves_the_later_save_available_on_failure(
) {
    let db = Db::open_in_memory().await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut save = save_as(false, "typed");
    save.plan.folder_id = Some(99999);
    let mut finished = finished();
    finished.path = stopped(directory.path(), &save.plan);
    let provisional = save_provisional(&db, &save, &finished, &running_transcript(), "local")
        .await
        .unwrap();
    assert!(provisional.folder_missing);
    assert_eq!(
        kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap()
            .folder_id,
        None
    );
    // The second claim fails atomically; Stop can still use its later save.
    assert!(
        save_provisional(&db, &save, &finished, &running_transcript(), "local")
            .await
            .is_none()
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_stopped_meeting_is_saved_whole_before_its_speakers_are_analysed() {
    // The defect this exists for: the note used to be written after the
    // speaker analysis, so a process that died during it left no note.
    // Nothing here runs a diarizer, and the note, its transcript and its
    // recording are all there. The recording was to be deleted and is
    // not: the labels are worked out from it.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    let dir = tempfile::tempdir().unwrap();
    let plan = told(true);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped_labelling(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(true, true, false),
        true,
    )
    .await
    .unwrap();

    assert!(saved.speaker_labels_pending);
    assert!(saved.recording_attached);
    assert_eq!(saved.recording_removal, None);
    assert!(wav.exists());
    let note = kw_notes_core::notes::get(db.pool(), saved.note_id)
        .await
        .unwrap()
        .unwrap();
    assert!(note.transcript.is_some());
    assert_eq!(
        speaker_job(&db, saved.note_id).await.as_deref(),
        Some("queued")
    );
    // The summary names speakers, so it waits for them.
    assert_eq!(summary_jobs(&db).await, 0);
    assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
    assert!(
        kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
            .await
            .unwrap()
            .is_none(),
        "no deletion is requested while the labels are waiting"
    );
}

#[tokio::test]
async fn a_recording_that_could_not_be_attached_is_recovered_into_the_same_note() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
        .execute(db.pool()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = told(false);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped_labelling(&db, transcribed(), &plan, &wav, 12.0, None, true)
        .await
        .unwrap();

    assert!(!saved.recording_attached);
    assert!(saved.recovery_completes_note);
    assert!(!saved.speaker_labels_pending);
    let note = kw_notes_core::notes::get(db.pool(), saved.note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.content, "typed");
    assert!(note.transcript.unwrap().contains("hello"));
    let details = note.recording_details.unwrap();
    assert!(
        details.starts_with("Recording sources: microphone."),
        "{details}"
    );
    assert!(details.contains("Press Recover"), "{details}");
    // Both are made from the recording Recover adds.
    assert_eq!(speaker_job(&db, saved.note_id).await, None);
    assert_eq!(summary_jobs(&db).await, 0);
    let offered = recovery::scan(&db, dir.path()).await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].note_id, Some(saved.note_id));

    sqlx::query("DROP TRIGGER reject_attachment")
        .execute(db.pool())
        .await
        .unwrap();
    let outcome = save_recovered_labelling(
        &db,
        &wav,
        &offered[0].storage_key,
        "",
        &[segment("hello again", 0.0, None)],
        "Recovered.",
        12.0,
        RecoveredAudio::Complete,
        offered[0].note_id,
    )
    .await
    .unwrap();

    let MeetingOutcome::Saved {
        note_id,
        recording_attached: true,
        ..
    } = outcome
    else {
        panic!("expected an attached recording, got {outcome:?}");
    };
    assert_eq!(note_id, saved.note_id);
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(notes, 1, "Recover made a second note");
    let note = kw_notes_core::notes::get(db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.content, "typed");
    assert_eq!(note.recording_details.as_deref(), Some("Recovered."));
    assert_eq!(summary_jobs(&db).await, 1);
    assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_note_that_cannot_claim_its_recording_either_is_still_saved() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    summaries_on(&db).await;
    for table in ["note_recordings", "meeting_provisional_notes"] {
        sqlx::query(&format!("CREATE TRIGGER reject_{table} BEFORE INSERT ON {table} BEGIN SELECT RAISE(FAIL, 'injected failure'); END"))
            .execute(db.pool()).await.unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let plan = told(false);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped_labelling(&db, transcribed(), &plan, &wav, 12.0, None, true)
        .await
        .unwrap();

    assert!(!saved.recording_attached);
    assert!(!saved.recovery_completes_note);
    assert_eq!(
        note_details(&db, saved.note_id).await.as_deref(),
        Some("Recording sources: microphone.")
    );
    assert!(!saved.speaker_labels_pending);
    assert_eq!(
        speaker_job(&db, saved.note_id).await.as_deref(),
        Some("failed")
    );
    // Nothing to wait for, so the note is summarised as it is.
    assert_eq!(summary_jobs(&db).await, 1);
}

#[tokio::test]
async fn a_recovered_meeting_is_saved_before_its_speakers_are_analysed() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(&wav, &told(true)).unwrap();
    let segments = [segment("hello", 0.0, None)];

    let outcome = save_recovered_labelling(
        &db,
        &wav,
        key,
        "typed",
        &segments,
        "Recovered.",
        12.0,
        RecoveredAudio::LabelSpeakers,
        None,
    )
    .await
    .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_removal,
        speaker_labels_pending,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert!(speaker_labels_pending);
    assert_eq!(recording_removal, None);
    assert!(wav.exists());
    assert_eq!(speaker_job(&db, note_id).await.as_deref(), Some("queued"));
}

#[tokio::test]
async fn a_recording_that_cannot_be_attached_keeps_its_plan_and_is_not_deleted() {
    // Its note claims it, so the WAV is still offered, and its plan decides
    // whether Recover keeps it.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
        .execute(db.pool()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = told(true);
    let wav = stopped(dir.path(), &plan);

    let saved = save_stopped(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(true, true, false),
    )
    .await
    .unwrap();

    assert!(!saved.recording_attached);
    assert_eq!(saved.recording_removal, None);
    assert!(wav.exists());
    assert!(
        !draft::sidecar_path(&wav).exists(),
        "the notes are in the note"
    );
    assert_eq!(draft::read_plan(&wav), Some(plan));
    let offered = recovery::scan(&db, dir.path()).await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].title.as_deref(), Some("Board review"));
}

#[tokio::test]
async fn a_recording_that_cannot_be_deleted_stays_attached_and_says_why() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    // A directory where the WAV should be: removing it fails on every
    // platform, as a file held open by another program would on Windows.
    let wav = dir.path().join("20261008-073000-3f2a9c1e.wav");
    std::fs::create_dir(&wav).unwrap();
    let plan = told(true);
    draft::write_plan(&wav, &plan).unwrap();

    let saved = save_stopped(
        &db,
        transcribed(),
        &plan,
        &wav,
        12.0,
        removal::recording_removal(true, true, false),
    )
    .await
    .unwrap();

    assert_eq!(
        saved.recording_removal,
        Some(RecordingRemoval::DeleteFailed)
    );
    let error = saved.recording_removal_error.unwrap();
    assert!(error.contains("20261008-073000-3f2a9c1e.wav"), "{error}");
    assert!(wav.exists());
    assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
        .await
        .unwrap()
        .is_some());
    // Said in the note as well as in the outcome, which only the Meetings
    // page shows, and only while it is open.
    assert_eq!(
        note_details(&db, saved.note_id).await.as_deref(),
        Some("Recording sources: microphone.")
    );
    assert_eq!(
        kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
            .await
            .unwrap()
            .unwrap()
            .status,
        "delete-failed"
    );
}

#[tokio::test]
async fn a_failed_deletion_says_in_the_note_what_became_of_the_file() {
    // Deletion fails before the file is touched: the attachment can't be
    // removed. With the file there, the note says it is still attached;
    // with it already gone -- as after a deletion whose commit failed once
    // the file had gone -- the note says it was deleted, which is what is
    // true of the file. The outcome says the deletion failed either way.
    for gone in [false, true] {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        sqlx::query("CREATE TRIGGER keep_attachment BEFORE DELETE ON note_recordings BEGIN SELECT RAISE(ABORT, 'injected detach failure'); END")
            .execute(db.pool()).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);
        if gone {
            std::fs::remove_file(&wav).unwrap();
        }

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, true, false),
        )
        .await
        .unwrap();

        assert_eq!(
            saved.recording_removal,
            Some(if gone {
                RecordingRemoval::DeletedUpdateFailed
            } else {
                RecordingRemoval::DeleteFailed
            })
        );
        let disposition = kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            disposition.status,
            if gone {
                "deleted-update-failed"
            } else {
                "delete-failed"
            }
        );
        assert!(disposition.can_retry);
        assert_eq!(
            note_details(&db, saved.note_id).await.as_deref(),
            Some("Recording sources: microphone.")
        );
    }
}

/* ------------------- what a stopped meeting's note says of its recording (KNEG-409) */

/// What `keep` hands `compose_stopped`: a meeting stopped under a plan
/// that does or doesn't ask for its recording to be deleted, with `notes`
/// typed.
fn save_as(delete_recording: bool, notes: &str) -> SaveAs {
    SaveAs {
        title: "Board review".into(),
        plan: told(delete_recording),
        notes: notes.into(),
        whole_pass_model: None,
        languages: Vec::new(),
        language_notice: None,
    }
}

/// A finished recording that heard the microphone.
fn finished() -> Finished {
    Finished {
        path: "20261008-073000-3f2a9c1e.wav".into(),
        duration_seconds: 12.0,
        clipped: 0,
        mic_delivered: Delivered::Audio,
        system_delivered: Delivered::Nothing,
        unwritten: None,
        lost: recorder::LostSources::default(),
        system_gaps: Vec::new(),
    }
}

/// A recording that lost `seconds` of audio to failed disk writes.
fn finished_with_a_gap(seconds: f64) -> Finished {
    Finished {
        unwritten: Some(recorder::Unwritten {
            seconds,
            first_error: "There is not enough space on the disk.".to_owned(),
        }),
        ..finished()
    }
}

/// KNEG-708: from the moment it is first saved, a note says which capture
/// stopped, rather than leaving an hour of silence to read as a quiet room.
#[test]
fn a_note_says_when_a_capture_stopped_before_the_meeting_did() {
    let mut recording = finished();
    recording.lost.microphone = Some(754.6);
    let sentence = "(The microphone stopped 12:34 into the recording";
    let (note, _) = compose_stopped(
        &save_as(false, ""),
        &recording,
        &chosen(true, false, false),
        0,
        None,
        None,
    )
    .unwrap();
    let details = note.recording_details.unwrap();
    assert!(details.contains(sentence), "{details}");
    assert!(!details.contains("sound output"), "{details}");
    let provisional = compose_provisional(
        &save_as(false, "typed"),
        &recording,
        &MeetingTranscript::default(),
        "local",
    )
    .unwrap();
    assert!(provisional.recording_details.unwrap().contains(sentence));
}

/// KNEG-733: the screen takes it back once the sound output is recorded again.
/// The note is where somebody looks for what the others said meanwhile.
#[test]
fn a_note_says_when_the_sound_output_could_not_be_recorded() {
    let details = |system_gaps: &[(f64, f64)], still: Option<f64>| {
        let mut recording = finished();
        recording.system_gaps = system_gaps.to_vec();
        recording.lost.system_audio = still;
        let (note, _) = compose_stopped(
            &save_as(false, ""),
            &recording,
            &chosen(true, false, false),
            0,
            None,
            None,
        )
        .unwrap();
        note.recording_details.unwrap()
    };
    let said = details(&[(600.0, 1500.4)], None);
    let sentence = "(The computer's sound output could not be recorded from about 10:00 to 25:00. \
        Anything played on it then, such as the other participants, is missing.)";
    assert!(said.contains(sentence), "{said}");
    // The recording's clock stands still while the microphone is gone as well.
    let said = details(&[(61.0, 61.2), (70.0, 80.0)], Some(90.0));
    let sentence =
        "recorded at about 1:01 and from about 1:10 to 1:20 and from about 1:30 to the end.";
    assert!(said.contains(sentence), "{said}");
    assert!(!details(&[], None).contains("sound output"));
}

/// KNEG-603: a recording that lost audio to a failed write was saved as
/// though it were whole. The note says what is missing, from the moment
/// it is first saved.
#[test]
fn a_note_says_when_its_recording_lost_audio_to_a_failed_write() {
    // The whole-recording pass ran over the shorter file.
    let (note, _) = compose_stopped(
        &save_as(false, ""),
        &finished_with_a_gap(2.4),
        &chosen(true, false, false),
        0,
        None,
        None,
    )
    .unwrap();
    let details = note.recording_details.unwrap();
    assert!(
        details.contains("(About 2 seconds of audio could not be written to the recording file"),
        "{details}"
    );
    assert!(details.contains("so it is missing them too"), "{details}");
    assert!(
        details.contains("The first failed write said: There is not enough space on the disk.)"),
        "{details}"
    );

    // The running transcript was sent the audio the file lost.
    let (note, _) = compose_stopped(
        &save_as(false, ""),
        &finished_with_a_gap(0.2),
        &chosen(true, true, false),
        0,
        None,
        None,
    )
    .unwrap();
    let details = note.recording_details.unwrap();
    assert!(details.contains("About 1 second of audio"), "{details}");
    assert!(!details.contains("missing them too"), "{details}");

    let provisional = compose_provisional(
        &save_as(false, "typed"),
        &finished_with_a_gap(3.0),
        &MeetingTranscript::default(),
        "local",
    )
    .unwrap();
    assert!(provisional
        .recording_details
        .unwrap()
        .contains("About 3 seconds of audio could not be written"));

    // A whole recording says nothing of the kind.
    let (note, _) = compose_stopped(
        &save_as(false, ""),
        &finished(),
        &chosen(true, false, false),
        0,
        None,
        None,
    )
    .unwrap();
    assert!(!note
        .recording_details
        .unwrap()
        .contains("could not be written"));
}

/// The transcript `select_transcript` chose: the whole-recording pass, a
/// finished local stream, or the running one kept because the pass
/// failed -- with a row, or none.
fn chosen(heard: bool, from_partials: bool, used_streaming: bool) -> SavedTranscript {
    SavedTranscript {
        segments: if heard {
            vec![segment("hello", 0.0, None)]
        } else {
            Vec::new()
        },
        notice: None,
        partial_note: None,
        from_partials,
        used_streaming,
    }
}

/// `keep`'s own wiring of the delete choice: the meeting's plan, whether
/// anything was transcribed, and whether that is the running transcript.
/// The note says why a recording it was asked to delete is kept from the
/// moment it is saved, since the outcome that says so is seen only on the
/// Meetings page.
#[test]
fn composing_a_note_does_not_claim_ownership_before_attachment() {
    for (whole, partials, expected) in [
        (true, false, RecordingRemoval::Deleted),
        (true, true, RecordingRemoval::KeptIncomplete),
        (false, false, RecordingRemoval::KeptUntranscribed),
    ] {
        let (note, planned) = compose_stopped(
            &save_as(true, "typed"),
            &finished(),
            &chosen(whole, partials, false),
            0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(planned, Some(expected));
        assert!(!note
            .recording_details
            .unwrap()
            .contains("The recording was kept"));
    }
}

#[tokio::test]
async fn timing_disagreement_preserves_the_full_meeting_and_prevents_deletion() {
    use kw_transcription_core::local::interpret;

    let short = r#"{"text":"We agree. Do not send.","segments":[{"text":"We agree.","start":0.0,"end":1.0}]}"#;
    let matching = r#"{"text":"We agree. Do not send.","segments":[{"text":"We agree.","start":0.0,"end":1.0},{"text":"Do not send.","start":1.0,"end":2.0}]}"#;
    let prose = r#"{"text":"We agree. Do not send."}"#;
    for (reply, uncertain) in [(short, true), (matching, false), (prose, false)] {
        let pass = WholePass::from_inference(interpret(200, reply))
            .unwrap()
            .unwrap();
        for speakers in [false, true] {
            let saved = select_transcript("local", &running_transcript(), None, true, async {
                Ok(unlabelled(&pass, speakers))
            })
            .await;
            assert!(!saved.from_partials);
            let (note, action) =
                compose_stopped(&save_as(true, ""), &finished(), &saved, 0, None, None).unwrap();
            let details = note.recording_details.unwrap();
            assert_eq!(
                details.contains(crate::transcript_words::TIMING_MISMATCH),
                uncertain
            );
            let rows = kw_notes_core::transcript::parse_stored(note.transcript.as_deref()).unwrap();
            assert_eq!(
                rows.iter()
                    .map(|row| row.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                pass.text
            );
            if uncertain {
                assert_eq!(action, Some(RecordingRemoval::KeptIncomplete));
                assert!(!can_label(&saved));
                assert_eq!(rows.len(), 1);
                assert!(rows[0].words.is_empty());
                assert!(rows[0].end_timestamp.is_none());
            } else {
                assert_eq!(action, Some(RecordingRemoval::Deleted));
            }
        }
    }
}

#[test]
fn mixed_intervals_and_unconfirmed_changes_keep_the_audio_for_correction() {
    let mut save = save_as(true, "typed");
    let mut alternative = chosen(true, true, false);
    alternative.partial_note = Some("Check the audio starting at 00:00:04.".into());
    let (note, action) = compose_stopped(
        &save,
        &finished(),
        &alternative,
        0,
        Some("provider ended"),
        None,
    )
    .unwrap();
    assert_eq!(action, Some(RecordingRemoval::KeptIncomplete));
    let details = note.recording_details.unwrap();
    assert!(details.contains("00:00:04"));
    assert!(!details.contains("no usable text"));

    save.language_notice = language::unconfirmed(Some("de"));
    let (note, action) = compose_stopped(
        &save,
        &finished(),
        &chosen(true, false, false),
        0,
        None,
        None,
    )
    .unwrap();
    assert_eq!(action, Some(RecordingRemoval::KeptIncomplete));
    assert!(note
        .recording_details
        .unwrap()
        .contains("last language change"));
}

#[tokio::test]
async fn recovered_full_text_with_conflicting_timings_is_not_reported_as_live_captions() {
    let db = Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(&wav, &told(true)).unwrap();
    let outcome = save_recovered_labelling(
        &db,
        &wav,
        key,
        "",
        &[segment("We agree. Do not send.", 0.0, None)],
        crate::transcript_words::TIMING_MISMATCH,
        12.0,
        RecoveredAudio::TimingMismatch,
        None,
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        MeetingOutcome::Saved {
            transcript_is_partials: false,
            recording_removal: Some(RecordingRemoval::KeptIncomplete),
            speaker_labels_pending: false,
            ..
        }
    ));
    assert!(wav.exists());
}

#[tokio::test]
async fn uncertain_intervals_cannot_delete_a_recovered_recording() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(&wav, &told(true)).unwrap();
    let segments = [
        segment("final words", 0.0, None),
        segment(
            "live fallback",
            4.0,
            Some(kw_meeting_core::AudioSource::Mic),
        ),
    ];
    let outcome = save_recovered_labelling(
        &db,
        &wav,
        key,
        "typed",
        &segments,
        "Check the audio at 00:00:04.",
        12.0,
        RecoveredAudio::Incomplete,
        None,
    )
    .await
    .unwrap();
    assert!(
        matches!(
            outcome,
            MeetingOutcome::Saved {
                transcript_is_partials: true,
                recording_removal: Some(RecordingRemoval::KeptIncomplete),
                speaker_labels_pending: false,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(wav.exists());
}

#[tokio::test]
async fn a_recovered_meeting_follows_the_delete_choice_beside_it() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    // Off now; the meeting was started with it on.
    deleting(&db, false).await;
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(&wav, &told(true)).unwrap();
    let segments = [segment("hello", 0.0, None)];

    let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
        .await
        .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_attached,
        recording_removal,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert!(recording_attached);
    assert_eq!(recording_removal, Some(RecordingRemoval::Deleted));
    assert!(!wav.exists());
    assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
    assert_eq!(
        kw_notes_core::recording_state::get(db.pool(), note_id, dir.path())
            .await
            .unwrap()
            .unwrap()
            .status,
        "deleted"
    );
}

#[tokio::test]
async fn a_recovered_meeting_was_transcribed_on_this_computer() {
    // KNEG-368. Recovery's transcript is the whole-recording pass, which
    // is always local; with nothing transcribed there is nothing to say.
    let mut said = Vec::new();
    for segments in [vec![segment("hello", 0.0, None)], Vec::new()] {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved { note_id, .. } = outcome else {
            panic!("expected a saved note, got {outcome:?}");
        };
        said.push(
            kw_notes_core::notes::get(db.pool(), note_id)
                .await
                .unwrap()
                .unwrap()
                .transcribed_by,
        );
    }
    assert_eq!(said, [Some(ON_THIS_COMPUTER.to_owned()), None]);
}

#[tokio::test]
async fn recovery_preserves_cloud_caption_disclosure_without_guessing_old_sidecars() {
    for provider in [
        Some("openai-realtime"),
        Some("local-streaming"),
        Some("unknown-provider"),
        None,
    ] {
        for has_transcript in [true, false] {
            let db = kw_storage::Db::open_in_memory().await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let (wav, key) = interrupted(dir.path());
            draft::write_plan(
                &wav,
                &MeetingPlan {
                    live_provider_id: provider.map(str::to_owned),
                    ..MeetingPlan::default()
                },
            )
            .unwrap();
            let segments = if has_transcript {
                vec![segment("hello", 0.0, None)]
            } else {
                Vec::new()
            };
            let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
                .await
                .unwrap();
            let MeetingOutcome::Saved { note_id, .. } = outcome else {
                panic!("not saved");
            };
            let note = kw_notes_core::notes::get(db.pool(), note_id)
                .await
                .unwrap()
                .unwrap();
            let expected = has_transcript.then(|| {
                crate::transcribed_by::with_live_provider("local", provider)
                    .unwrap()
                    .to_json()
                    .unwrap()
            });
            assert_eq!(note.transcribed_by, expected);
            if provider == Some("openai-realtime") && has_transcript {
                assert!(note.transcribed_by.unwrap().contains("OpenAI Realtime"));
            }
        }
    }
}

#[tokio::test]
async fn a_recovered_meeting_with_only_typed_notes_keeps_its_recording() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    draft::write_plan(&wav, &told(true)).unwrap();

    let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
        .await
        .unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_removal,
        ..
    } = outcome
    else {
        panic!("expected a saved note, got {outcome:?}");
    };
    assert_eq!(recording_removal, Some(RecordingRemoval::KeptUntranscribed));
    assert!(wav.exists());
    assert_eq!(
        note_details(&db, note_id).await.as_deref(),
        Some("Recovered.")
    );
    assert_eq!(
        kw_notes_core::recording_state::get(db.pool(), note_id, dir.path())
            .await
            .unwrap()
            .unwrap()
            .status,
        "kept-untranscribed"
    );
}

#[tokio::test]
async fn a_recovered_meeting_with_no_plan_follows_the_setting_and_an_old_plan_keeps() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    deleting(&db, true).await;
    let segments = [segment("hello", 0.0, None)];

    // No plan beside it: the setting now decides.
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            MeetingOutcome::Saved {
                recording_removal: Some(RecordingRemoval::Deleted),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!wav.exists());

    // A plan written before the choice existed reads as keep.
    let dir = tempfile::tempdir().unwrap();
    let (wav, key) = interrupted(dir.path());
    std::fs::write(
        draft::plan_path(&wav),
        br#"{"title":"Standup","folderId":null}"#,
    )
    .unwrap();
    let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            MeetingOutcome::Saved {
                recording_removal: None,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(wav.exists());
}

#[tokio::test]
async fn discarded_notes_are_kept_and_both_sidecars_go_with_the_recording() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = told(true);
    let wav = stopped(dir.path(), &plan);
    std::fs::remove_file(&wav).unwrap(); // the recorder deleted it

    discard::begin(&wav, "typed\n".into(), &plan, at(9, 30)).unwrap();
    let id = discard::finish(&db, &wav).await.unwrap().unwrap();
    let note = kw_notes_core::notes::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.title, "Board review");
    assert_eq!(note.content, "typed");
    assert!(!draft::sidecar_path(&wav).exists());
    assert!(!draft::plan_path(&wav).exists());

    // Nothing typed: no note, and nothing left beside the deleted WAV.
    let wav = stopped(dir.path(), &plan);
    std::fs::remove_file(&wav).unwrap();
    discard::begin(&wav, "  ".into(), &plan, at(9, 30)).unwrap();
    assert_eq!(discard::finish(&db, &wav).await.unwrap(), None);
    assert!(!draft::sidecar_path(&wav).exists());
    assert!(!draft::plan_path(&wav).exists());
}

#[tokio::test]
async fn discarded_notes_that_cannot_be_saved_stay_beside_the_deleted_recording() {
    // A failed receipt keeps all recovery data until a later refresh succeeds.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    sqlx::query("CREATE TRIGGER refuse_notes BEFORE INSERT ON notes BEGIN SELECT RAISE(FAIL, 'injected note failure'); END")
        .execute(db.pool()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = told(true);
    let wav = stopped(dir.path(), &plan);
    std::fs::remove_file(&wav).unwrap();

    discard::begin(&wav, "typed".into(), &plan, at(9, 30)).unwrap();
    assert!(discard::finish(&db, &wav).await.is_err());
    assert!(draft::sidecar_path(&wav).exists());
    assert!(draft::plan_path(&wav).exists());
    assert!(draft::discard_pending(&wav).unwrap());
}

#[test]
fn a_declined_provider_is_refused_with_its_reason_and_not_a_generic_message() {
    // The screen must not offer "no client for tinfoil-realtime" when the
    // truth is that it is refused on purpose.
    let reason = kw_meeting_core::declined("tinfoil-realtime").unwrap();
    assert!(reason.contains("attestation"), "{reason}");
    assert!(kw_meeting_core::client("tinfoil-realtime").is_none());
}

#[test]
fn a_saved_note_keeps_each_sources_delivery_facts_without_guessing_why() {
    let mut content = "The transcript.".to_owned();
    append_delivery_facts(&mut content, Delivered::Audio, Delivered::Nothing);

    assert_eq!(
        content,
        "The transcript.\n\nRecording sources:\n\
         - Microphone: delivered non-silent audio.\n\
         - System audio: opened but delivered no audio blocks."
    );

    let expected = [
        (Delivered::NotCaptured, "was not captured"),
        (Delivered::Nothing, "opened but delivered no audio blocks"),
        (Delivered::Silence, "delivered only digital silence"),
        (Delivered::Audio, "delivered non-silent audio"),
    ];
    for (state, fact) in expected {
        assert_eq!(state.note_fact(), fact);
    }
}
