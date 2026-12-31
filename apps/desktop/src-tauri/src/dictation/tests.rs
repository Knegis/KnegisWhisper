#[test]
fn local_languages_validate_count_codes_and_duplicates() {
    assert!(super::validated_local_languages(vec![]).unwrap().is_empty());
    assert!(super::validated_local_languages(vec!["sv".into(), "en".into()]).is_ok());
    assert!(super::validated_local_languages(vec!["sv".into(), "sv".into()]).is_err());
    assert!(super::validated_local_languages(vec!["sv".into(), "en".into(), "de".into()]).is_err());
    assert!(super::validated_local_languages(vec!["invalid".into()]).is_err());
}
use super::*;

/* ---------------------------------------- settling on exit (KNEG-568) */

#[test]
fn exit_waits_only_for_transcription_and_insertion() {
    assert!(!waits_for_exit(SessionState::Idle));
    assert!(!waits_for_exit(SessionState::Recording));
    assert!(waits_for_exit(SessionState::Transcribing));
    assert!(waits_for_exit(SessionState::Inserting));
}

#[tokio::test]
async fn idle_and_recording_do_not_delay_exit() {
    use std::future::Future as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Waker};

    for state in [SessionState::Idle, SessionState::Recording] {
        let looks = AtomicUsize::new(0);
        let mut wait = Box::pin(until_settled(
            || {
                looks.fetch_add(1, Ordering::SeqCst);
                state
            },
            std::time::Duration::from_millis(1),
        ));
        assert_eq!(
            wait.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
        assert_eq!(looks.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn exit_waits_through_transcription_and_insertion_until_idle() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let looks = AtomicUsize::new(0);
    until_settled(
        || match looks.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => SessionState::Transcribing,
            2 | 3 => SessionState::Inserting,
            _ => SessionState::Idle,
        },
        std::time::Duration::from_millis(1),
    )
    .await;
    assert_eq!(looks.load(Ordering::SeqCst), 5);
}

#[test]
fn exit_refuses_a_start_but_allows_a_press_that_finishes() {
    for state in [
        SessionState::Idle,
        SessionState::Recording,
        SessionState::Transcribing,
        SessionState::Inserting,
    ] {
        assert!(press_allowed(false, state));
    }
    assert!(!press_allowed(true, SessionState::Idle));
    assert!(press_allowed(true, SessionState::Recording));
}

/* ------------------------------------ the language a route sends (KNEG-370) */

#[test]
fn the_route_report_matches_actual_execution_on_lan_and_loopback_servers() {
    for (host, leaves_device) in [
        ("127.0.0.1", false),
        ("localhost", false),
        ("192.168.10.8", true),
    ] {
        let route = Transport::HttpBatch {
            provider: "self-hosted".into(),
            endpoint: format!("http://{host}/v1/audio/transcriptions"),
            model: "fixture".into(),
            auth: kw_transcription_core::route::Auth::none(),
            language: None,
            max_upload_bytes: None,
        };
        assert_eq!(!route.on_device(), leaves_device);
        assert_eq!(route_report(Ok(route)).leaves_device, leaves_device);
    }
}

#[test]
fn the_route_report_names_the_language_sent_only_on_a_cloud_route() {
    use kw_transcription_core::{Auth, ProviderClientKind, RouteError};

    let local = route_report(Ok(Transport::Local {
        languages: vec!["sv".into()],
    }));
    assert!(local.is_local);
    assert_eq!(local.cloud_language, None, "local Whisper is not sent one");

    let batch = route_report(Ok(Transport::HttpBatch {
        provider: "openai".into(),
        endpoint: "https://api.openai.com/v1/audio/transcriptions".into(),
        model: "whisper-1".into(),
        auth: Auth::none(),
        max_upload_bytes: None,
        language: Some("sv".into()),
    }));
    assert_eq!(batch.destination, "openai");
    assert_eq!(batch.cloud_language.as_deref(), Some("sv"));
    assert_eq!(batch.cloud_model.as_deref(), Some("whisper-1"));
    assert_eq!(local.cloud_model, None);

    let detecting = route_report(Ok(Transport::HttpBatch {
        provider: "openai".into(),
        endpoint: "https://api.openai.com/v1/audio/transcriptions".into(),
        model: "whisper-1".into(),
        auth: Auth::none(),
        max_upload_bytes: None,
        language: None,
    }));
    assert_eq!(detecting.cloud_language, None);

    let client = route_report(Ok(Transport::ProviderClient {
        provider: ProviderClientKind::Corti,
        model: Some("corti-transcribe".into()),
        language: Some("en".into()),
        max_upload_bytes: None,
        corti: None,
    }));
    assert_eq!(client.destination, "corti");
    assert_eq!(client.cloud_language.as_deref(), Some("en"));

    let failed = route_report(Err(RouteError::SelfHostedNotConfigured));
    assert!(failed.problem.is_some());
    assert_eq!(
        failed.cloud_language, None,
        "nothing is sent on a failed route"
    );
}

/* ------------------------------- a press during a model switch (KNEG-388) */

#[test]
fn a_start_is_refused_in_plain_words_while_the_model_is_switching() {
    assert_eq!(start_refusal(false), None);
    let refusal = start_refusal(true).expect("a switch in progress refuses the start");
    assert_eq!(
        refusal,
        "Dictation didn't start: the transcription model is still changing. Try again in a moment."
    );
}

#[test]
fn a_push_to_talk_release_finishes_only_what_its_press_started() {
    // Before KNEG-388 the release toggled whatever state it found: a press
    // that was refused, failed to open the microphone, or finished a
    // recording left the session idle, and the release started a new one
    // that nothing would end.
    assert_eq!(release_generation(&Ok(Pressed::Started(7))), Some(7));
    assert!(release_generation(&Ok(Pressed::Ignored)).is_none());
    assert!(release_generation(&Ok(Pressed::Finished(
        kw_app_core::dictation::Outcome::Cancelled
    )))
    .is_none());
    assert!(release_generation(&Err(start_refusal(true).unwrap_or_default())).is_none());
    assert!(release_generation(&Err("could not open the microphone".to_owned())).is_none());
}

/* ------------------------------- the microphone, kept across restarts (KNEG-341) */

#[tokio::test]
async fn a_chosen_microphone_is_read_back_as_the_command_writes_it() {
    // `dictation_set_device` writes the trimmed name, or removes the key.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let pool = db.pool();
    assert_eq!(
        load_device(&db).await,
        None,
        "never chosen is the system default"
    );

    kw_storage::settings::set(pool, INPUT_DEVICE_KEY, &"Headset (Jabra Evolve2 65)")
        .await
        .unwrap();
    assert_eq!(
        load_device(&db).await.as_deref(),
        Some("Headset (Jabra Evolve2 65)")
    );

    kw_storage::settings::remove(pool, INPUT_DEVICE_KEY)
        .await
        .unwrap();
    assert_eq!(load_device(&db).await, None, "back to the system default");
}

#[test]
fn a_blank_microphone_name_is_the_system_default() {
    assert_eq!(chosen_device(Some("   ".to_owned())), None);
    assert_eq!(chosen_device(None), None);
    assert_eq!(
        chosen_device(Some(" USB Mic ".to_owned())).as_deref(),
        Some("USB Mic")
    );
}

/* --------------------------------------------- which local engine */

#[test]
fn a_selected_sherpa_model_never_falls_through_to_whisper() {
    // The rule two callers now share, and the reason sharing it was worth
    // doing: `meeting.rs`'s whole-recording pass had its own version that
    // knew only about `WhisperServer`, so on a machine with a Parakeet
    // model selected -- the documented one-local-engine state -- the pass
    // failed and every meeting note silently became the live partials.
    // Found by a person reading a saved note, not by anything here.
    use std::sync::{Arc, RwLock};

    let policy = || kw_network_policy::NetworkPolicy::new().expect("a policy");
    let server = || WhisperServer::new(policy(), 1, None);

    let nothing: crate::local_asr::Selection = Arc::new(RwLock::new(None));
    assert!(local_engine(&nothing, None)
        .expect("no engine at all is a state, not an error")
        .is_none());
    assert!(
        local_engine(&nothing, Some(server()))
            .expect("whisper alone is fine")
            .is_some(),
        "with no sherpa selection the whisper server is the engine"
    );

    // The assertion that matters. A selected model that cannot be built is
    // an error **even when whisper is available**, because audio going
    // somewhere the screen did not name is worse than a refusal.
    let broken: crate::local_asr::Selection = Arc::new(RwLock::new(Some("not-a-model".to_owned())));
    let err = local_engine(&broken, None).expect_err("a broken selection is an error");
    assert!(err.contains("not-a-model"), "{err}");
    assert!(
        local_engine(&broken, Some(server())).is_err(),
        "a broken sherpa selection must not quietly become a whisper dictation"
    );
}

#[tokio::test]
async fn interrupted_input_reopens_once_only_when_history_is_enabled() {
    let entry = HistoryEntry {
        text: "Fiktiv text åäö".into(),
        raw_text: None,
        duration_ms: Some(2000),
        provider: Some("local".into()),
        model: None,
        error: None,
        failed: false,
        cut_short: None,
    };
    for (enabled, acknowledged, cleared) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history.db");
        let db = Db::open(&path).await.unwrap();
        kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &enabled)
            .await
            .unwrap();
        let history = DbHistory::new(db.clone());
        let staged = history.stage_delivery(&entry).await;
        assert_eq!(staged.is_some(), enabled);
        if cleared {
            transcriptions::clear(db.pool()).await.unwrap();
        }
        if acknowledged {
            let result = history
                .finish_delivery(staged.unwrap(), entry.clone())
                .await;
            assert_eq!(result.is_some(), !cleared);
        }
        db.close().await;
        for _ in 0..2 {
            let db = Db::open(&path).await.unwrap();
            let rows = transcriptions::recent(db.pool(), 10, None).await.unwrap();
            if enabled && !cleared {
                assert_eq!(rows.len(), 1);
                let row = rows.first().unwrap();
                assert_eq!(row.text, entry.text);
                assert_eq!(row.raw_text, None);
                assert_eq!(
                    row.error_code.as_deref(),
                    (!acknowledged).then_some(transcriptions::DELIVERY_UNCONFIRMED)
                );
            } else {
                assert!(rows.is_empty());
            }
            db.close().await;
        }
    }
}

#[tokio::test]
async fn a_rejected_delivery_confirmation_never_claims_an_unconfirmed_success() {
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    let mut entry = HistoryEntry {
        text: "Fiktiv text åäö".into(),
        raw_text: None,
        duration_ms: None,
        provider: None,
        model: None,
        error: None,
        failed: false,
        cut_short: Some(CutShort::MicrophoneLost),
    };
    let id = history.stage_delivery(&entry).await.unwrap();
    sqlx::query(
        "CREATE TRIGGER reject_delivery BEFORE UPDATE ON transcriptions
        BEGIN SELECT RAISE(FAIL, 'test persistence failure'); END;",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert_eq!(history.finish_delivery(id, entry.clone()).await, None);
    entry.failed = true;
    entry.error = Some("Paste failed.".to_owned());
    assert_eq!(history.finish_delivery(id, entry).await, Some(id));
    let rows = transcriptions::recent(db.pool(), 10, None).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows.first().unwrap().error_code.as_deref(),
        Some(transcriptions::DELIVERY_UNCONFIRMED)
    );
    let message = rows.first().unwrap().error_message.as_deref().unwrap();
    assert!(message.contains(&CutShort::MicrophoneLost.note()));
    assert!(message.contains("Paste was not confirmed"));
    assert_eq!(rows.first().unwrap().text, "Fiktiv text åäö");
}

/// KNEG-706: the row that said a dictation failed becomes the row that holds it.
#[tokio::test]
async fn a_retried_recording_replaces_its_failed_row() {
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    let entry = |text: &str, error: Option<&str>| HistoryEntry {
        text: text.to_owned(),
        raw_text: None,
        provider: None,
        model: None,
        duration_ms: Some(1_800_000),
        error: error.map(str::to_owned),
        failed: error.is_some(),
        cut_short: Some(CutShort::Limit { minutes: 30 }),
    };
    let id = history.record(entry("", Some("offline"))).await.unwrap();
    assert_eq!(
        history.recover(id, entry("what was said", None)).await,
        Some(id)
    );
    let rows = transcriptions::recent(db.pool(), 10, None).await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = rows.first().unwrap();
    assert_eq!(
        (row.text.as_str(), row.status.as_str()),
        ("what was said", "completed")
    );
    assert_eq!(
        row.error_code.as_deref(),
        Some(transcriptions::CUT_SHORT),
        "the reason for the failure is gone; that it was cut short is not"
    );

    // Cleared history stays cleared.
    let id = history.record(entry("", Some("offline"))).await.unwrap();
    transcriptions::clear(db.pool()).await.unwrap();
    assert_eq!(history.recover(id, entry("later", None)).await, None);
    assert!(transcriptions::recent(db.pool(), 10, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn history_is_on_unless_switched_off() {
    // A user who has never opened settings expects to find what they just
    // dictated. The command layer defaults to `true` for the same key, and
    // the two defaults have to stay equal or the screen reports the
    // opposite of what the sink is doing.
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    assert!(history.enabled().await);

    kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &false)
        .await
        .unwrap();
    // Read per dictation, so the next one is not written down -- no
    // relaunch. Until 2026-08-31 this was the only way to get here, because
    // nothing in the application could write the key.
    assert!(!history.enabled().await);

    kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &true)
        .await
        .unwrap();
    // Back on. A switch that only goes one way is not a switch, and the one
    // this replaced went neither.
    assert!(history.enabled().await);

    kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &"invalid")
        .await
        .unwrap();
    assert!(read_history_enabled(&db).await.is_err());
    assert!(!history.enabled().await);
}

#[test]
fn leaving_the_local_model_needs_a_service_to_go_to() {
    let local = kw_transcription_core::RouteSettings {
        use_local_whisper: true,
        transcription_mode: Some("local".to_owned()),
        ..Default::default()
    };
    // The same words for both, so they can't say where dictation goes now.
    for stored in [
        local.clone(),
        kw_transcription_core::RouteSettings::default(),
    ] {
        let Err(crate::commands::ActionError::Busy(refusal)) =
            routing::local_or_provider(stored, false)
        else {
            panic!("refused");
        };
        assert!(!refusal.contains("this computer"), "{refusal}");
    }
    let chosen = kw_transcription_core::RouteSettings {
        cloud_transcription_provider: Some("groq".to_owned()),
        ..local
    };
    let left = routing::local_or_provider(chosen, false).unwrap();
    assert_eq!(left.transcription_mode.as_deref(), Some("providers"));
    assert!(!left.use_local_whisper);
    // To the local model there is always a way.
    let back =
        routing::local_or_provider(kw_transcription_core::RouteSettings::default(), true).unwrap();
    assert_eq!(back.transcription_mode.as_deref(), Some("local"));
}

#[tokio::test]
async fn saved_route_preserves_local_choice_and_stops_on_read_failure() {
    let db = Db::open_in_memory().await.unwrap();
    // A new profile has chosen nothing, so there is nowhere to send speech.
    assert_eq!(
        resolve_saved_route(&db).await,
        Err(kw_transcription_core::RouteError::NothingChosen.to_string())
    );
    kw_storage::settings::set(
        db.pool(),
        ROUTE_SETTINGS_KEY,
        &serde_json::json!({"transcriptionMode": "local"}),
    )
    .await
    .unwrap();
    assert!(matches!(
        resolve_saved_route(&db).await,
        Ok(Transport::Local { .. })
    ));
    kw_storage::settings::set(db.pool(), ROUTE_SETTINGS_KEY, &"invalid")
        .await
        .unwrap();
    assert!(resolve_saved_route(&db).await.is_err());
    db.pool().close().await;
    assert!(resolve_saved_route(&db).await.is_err());
}

#[tokio::test]
async fn switching_history_off_removes_nothing_already_written() {
    // The claim the Dictation screen makes in words next to the toggle, and
    // the whole difference between it and Clear history. Off stops new
    // rows; it is not a delete.
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());

    let id = history
        .record(HistoryEntry {
            text: "said before it was switched off".to_owned(),
            raw_text: None,
            provider: None,
            model: None,
            duration_ms: None,
            error: None,
            failed: false,
            cut_short: None,
        })
        .await
        .expect("an id");

    kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &false)
        .await
        .unwrap();

    assert!(!history.enabled().await);
    let row = transcriptions::get(db.pool(), id).await.unwrap();
    assert_eq!(
        row.map(|r| r.text).as_deref(),
        Some("said before it was switched off"),
    );
}

#[tokio::test]
async fn the_pre_cleanup_transcript_is_not_kept_unless_asked_for() {
    // The default, and the reason it is the default: switching it on stores
    // a second copy of what someone said. Before this setting existed the
    // answer was `false` with no way to change it, which is how a bench
    // check ended up needing a second transcriber to find out whether
    // cleanup had done anything.
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    assert!(!history.keep_raw_text().await);

    kw_storage::settings::set(db.pool(), KEEP_RAW_TEXT_KEY, &true)
        .await
        .unwrap();
    // Read per dictation, so the next one keeps it -- no relaunch.
    assert!(history.keep_raw_text().await);
}

#[tokio::test]
async fn a_recorded_entry_round_trips_with_its_status() {
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());

    let id = history
        .record(HistoryEntry {
            text: "hello there".to_owned(),
            raw_text: None,
            provider: Some("local".to_owned()),
            model: Some("tiny".to_owned()),
            duration_ms: Some(1500),
            error: None,
            failed: false,
            cut_short: None,
        })
        .await
        .expect("an id");

    let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
    assert_eq!(row.text, "hello there");
    assert_eq!(row.status, "completed");
    assert_eq!(row.route_kind.as_deref(), Some("dictation"));
    assert!(!row.has_audio);
}

#[tokio::test]
async fn a_failure_is_recorded_as_failed_with_its_reason() {
    // The row is how a user finds out why nothing was inserted.
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());

    let id = history
        .record(HistoryEntry {
            text: String::new(),
            raw_text: None,
            provider: Some("openai".to_owned()),
            model: None,
            duration_ms: Some(900),
            error: Some("provider returned 429".to_owned()),
            failed: true,
            cut_short: None,
        })
        .await
        .expect("an id");

    let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.error_message.as_deref(), Some("provider returned 429"));
}

#[tokio::test]
async fn a_dictation_cut_short_says_so_on_its_row_and_a_failure_keeps_its_reason() {
    // KNEG-602.
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    let entry = |failed: bool| HistoryEntry {
        text: "the first half hour".to_owned(),
        raw_text: None,
        provider: None,
        model: None,
        duration_ms: Some(30 * 60 * 1000),
        error: failed.then(|| "provider returned 413".to_owned()),
        failed,
        cut_short: (!failed).then_some(CutShort::Limit { minutes: 30 }),
    };

    let id = history.record(entry(false)).await.unwrap();
    let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
    assert_eq!(row.status, "completed");
    assert_eq!(row.error_code.as_deref(), Some(transcriptions::CUT_SHORT));
    assert_eq!(
        row.error_message.as_deref(),
        Some("Only the first 30 minutes were kept.")
    );

    let id = history.record(entry(true)).await.unwrap();
    let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.error_code, None);
    assert_eq!(row.error_message.as_deref(), Some("provider returned 413"));
}

#[tokio::test]
async fn capture_and_delivery_warnings_survive_both_history_write_paths() {
    let db = Db::open_in_memory().await.unwrap();
    let history = DbHistory::new(db.clone());
    for why in [CutShort::MicrophoneLost, CutShort::Limit { minutes: 30 }] {
        for failed in [false, true] {
            let mut entry = HistoryEntry {
                text: "what was said".to_owned(),
                raw_text: None,
                provider: None,
                model: None,
                duration_ms: None,
                error: None,
                failed: false,
                cut_short: Some(why),
            };
            let staged = history.stage_delivery(&entry).await.unwrap();
            entry.failed = failed;
            entry.error = failed.then(|| "Check for a partial insertion.".to_owned());
            assert_eq!(
                history.finish_delivery(staged, entry.clone()).await,
                Some(staged)
            );
            let direct = history.record(entry).await.unwrap();
            for id in [staged, direct] {
                let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
                assert_eq!(row.status, if failed { "failed" } else { "completed" });
                assert_eq!(row.text, "what was said");
                assert_eq!(row.error_code.as_deref(), Some(transcriptions::CUT_SHORT));
                let message = row.error_message.unwrap();
                assert_eq!(message.matches(&why.note()).count(), 1);
                assert_eq!(message.contains("partial insertion"), failed);
            }
        }
    }
}

#[test]
fn the_floating_microphone_hears_a_failure_or_a_cut_and_never_a_dictations_text() {
    use kw_app_core::dictation::Outcome;
    let inserted = |cut_short| Outcome::Inserted {
        text: "private words".to_owned(),
        clipboard_restored: true,
        history_id: None,
        cut_short,
    };
    assert_eq!(
        overlay_message(&inserted(Some(CutShort::MicrophoneLost))),
        Some(OverlayMessage::CutShort(CutShort::MicrophoneLost))
    );
    assert_eq!(overlay_message(&inserted(None)), None);
    assert_eq!(
        overlay_message(&Outcome::Failed {
            at: SessionState::Idle,
            message: "no key".to_owned(),
            history_id: None
        }),
        Some(OverlayMessage::Failed("no key".to_owned()))
    );
    assert_eq!(overlay_message(&Outcome::NothingHeard), None);
    assert_eq!(overlay_message(&Outcome::Cancelled), None);
}

#[tokio::test]
async fn history_never_claims_to_have_kept_audio() {
    // Nothing on the dictation path retains the recording, so `has_audio`
    // must not say otherwise -- a row claiming audio that is not there sends
    // the user looking for a file that never existed.
    let db = Db::open_in_memory().await.unwrap();
    let id = DbHistory::new(db.clone())
        .record(HistoryEntry {
            text: "x".to_owned(),
            raw_text: None,
            provider: None,
            model: None,
            duration_ms: None,
            error: None,
            failed: false,
            cut_short: None,
        })
        .await
        .unwrap();

    assert!(
        !transcriptions::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap()
            .has_audio
    );
}

#[test]
fn insertion_reports_whether_this_platform_can_do_it_at_all() {
    // On Windows this is supported; elsewhere it is honestly not, and the
    // settings screen has to be able to say so rather than failing at the
    // end of a dictation.
    let inserter = ClipboardInserter::new();
    assert_eq!(inserter.is_supported(), cfg!(target_os = "windows"));
}

#[tokio::test]
async fn an_unsupported_platform_refuses_insertion_without_promising_a_history_row() {
    if ClipboardInserter::new().is_supported() {
        return;
    }
    let err = ClipboardInserter::new().insert("hello").await.unwrap_err();
    assert!(matches!(
        err,
        DictationError::Insertion(InsertionFailure::Unsupported)
    ));
    assert!(!err.to_string().contains("history"));
}

#[derive(Debug)]
struct NothingToStart;

#[async_trait::async_trait]
impl crate::local_llm::StartText for NothingToStart {
    async fn start(&self, _: &str) -> Result<(), String> {
        panic!("cleanup is off, so nothing is started");
    }
}

#[tokio::test]
async fn cleanup_returns_the_transcript_unchanged_when_it_is_switched_off() {
    // Off is the default, and the raw transcript is the right answer rather
    // than an error.
    let policy = NetworkPolicy::new().unwrap();
    let credentials: Arc<dyn CredentialStore> = Arc::new(kw_security::MemoryCredentialStore::new());
    let cleanup = ModelCleanup::new(
        policy,
        credentials,
        Arc::new(RwLock::new(None)),
        crate::local_llm::LocalEndpoint::default(),
        Arc::new(NothingToStart),
    );

    assert_eq!(cleanup.clean("um, hello there").await, "um, hello there");
}

#[tokio::test]
async fn the_microphone_thread_answers_even_with_no_microphone() {
    let gate = Arc::default();
    let recorder = MicRecorder::spawn_with(gate, |_| Err("invented missing microphone".into()));
    let answer = tokio::time::timeout(std::time::Duration::from_secs(2), recorder.start())
        .await
        .unwrap();
    assert!(matches!(answer, Err(DictationError::Microphone(_))));
    recorder.cancel().await;
}

#[tokio::test]
async fn microphone_check_refuses_dictation_before_the_capture_factory_runs() {
    let gate = Arc::new(crate::capture_interlock::CaptureInterlock::default());
    let checking = gate.check().unwrap();
    let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let recorder = MicRecorder::spawn_with(Arc::clone(&gate), {
        let opened = Arc::clone(&opened);
        move |_| {
            opened.store(true, std::sync::atomic::Ordering::Release);
            Err("invented missing microphone".into())
        }
    });
    assert!(recorder.start().await.is_err());
    assert!(!opened.load(std::sync::atomic::Ordering::Acquire));
    drop(checking);
    assert!(recorder.start().await.is_err());
    assert!(opened.load(std::sync::atomic::Ordering::Acquire));
}

/// Explicit opt-in hardware smoke; the ordinary thread reply proof above uses a fake factory.
#[tokio::test]
#[ignore = "opens the real microphone"]
async fn a_real_microphone_thread_answers_or_reports_open_failure() {
    let recorder = MicRecorder::spawn();
    let answer = tokio::time::timeout(std::time::Duration::from_secs(10), recorder.start())
        .await
        .expect("microphone driver answered");
    match answer {
        Ok(()) => recorder.cancel().await,
        Err(error) => assert!(matches!(error, DictationError::Microphone(_))),
    }
}

/// A recording that starts hands its level to the meter once, and that
/// level ends with the recording (KNEG-371). Like the test above it opens
/// the real default microphone where there is one, and is ignored for
/// the same reason; on a machine with none, the start fails and nothing
/// is handed over.
#[tokio::test]
#[ignore = "opens the real microphone"]
async fn a_started_recording_hands_its_level_over_and_it_ends_with_the_recording() {
    let handed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorder = MicRecorder::spawn().with_on_level({
        let handed = Arc::clone(&handed);
        move |reader| handed.lock().unwrap().push(reader)
    });

    if recorder.start().await.is_err() {
        assert!(handed.lock().unwrap().is_empty(), "no recording, no level");
        return;
    }
    let reader = {
        let handed = handed.lock().unwrap();
        assert_eq!(handed.len(), 1, "one level per recording started");
        handed[0].clone()
    };
    assert!(reader.take().is_some(), "the recording is running");

    recorder.cancel().await;
    // `cancel` is a message to the microphone thread, which drops the
    // capture when it reads it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while reader.take().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "the level outlived the cancelled recording"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn finishing_without_starting_is_an_error_rather_than_a_hang() {
    let recorder = MicRecorder::spawn();
    let err = recorder.finish().await.unwrap_err();
    assert!(err.to_string().contains("not open"), "{err}");
}

#[tokio::test]
async fn cancelling_twice_is_harmless() {
    let recorder = MicRecorder::spawn();
    recorder.cancel().await;
    recorder.cancel().await;
}

#[test]
fn the_chosen_device_reads_back() {
    let recorder = MicRecorder::spawn();
    assert_eq!(recorder.preferred_device(), None);
    recorder.set_device(Some("USB mic".to_owned()));
    assert_eq!(recorder.preferred_device(), Some("USB mic".to_owned()));
}
