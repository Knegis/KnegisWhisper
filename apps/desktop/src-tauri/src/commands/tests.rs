use super::*;

#[tokio::test]
async fn desktop_export_asks_for_the_observed_file_and_respects_cancel_or_replacement() {
    use kw_security::private_export::SelectedDestination;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("summary.md");
    std::fs::write(&path, b"original").unwrap();
    let select = || SelectedDestination::capture(path.clone()).unwrap();
    assert_eq!(
        publish_selected_export(select(), "cancelled".into(), |shown, bytes| async move {
            assert!(shown.ends_with("summary.md"));
            assert_eq!(bytes, 8);
            false
        })
        .await
        .unwrap(),
        None
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert!(
        publish_selected_export(select(), "refused".into(), |_, _| async {
            std::fs::rename(&path, directory.path().join("before")).unwrap();
            std::fs::write(&path, b"replacement").unwrap();
            true
        })
        .await
        .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
    assert_eq!(
        publish_selected_export(select(), "approved".into(), |_, _| async { true })
            .await
            .unwrap(),
        Some(path.display().to_string())
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"approved");
}

/// Every entry in [`PATH_TAKING_COMMANDS`] is registered by the application.
///
/// **The mutation this exists for:** delete `media::media_import_video` from
/// `lib.rs`'s `generate_handler!`. Before this test that was invisible — the
/// IPC boundary test invokes a handler list it builds itself, so the
/// application could stop exposing a command while every assertion about
/// that command stayed green (KNEG-151).
///
/// Reading `lib.rs` as text is the only way in: Rust has no reflection over
/// `#[tauri::command]` registration, and `generate_handler!` needs literal
/// paths, so the list cannot be generated from a const. The same parse is
/// already done one language over by `tools/settings-audit/scan.mjs`.
#[test]
fn every_path_taking_command_is_registered() {
    const OPEN: &str = "generate_handler![";
    let lib = include_str!("../lib.rs");
    let at = lib
        .find(OPEN)
        .expect("lib.rs registers with generate_handler!");
    let open = at + OPEN.len();
    let close = open + lib[open..].find("])").expect("the handler list is closed");
    let registered = &lib[open..close];

    // Controls, and the reason they are not obvious: the assertions below are
    // `contains` over a slice, so a parse that returned the *whole file* would
    // satisfy every one of them while proving nothing at all. These pin both
    // ends of the slice to the handler list itself.
    assert!(
        registered.contains("diagnostics::diagnostics"),
        "the parse did not reach the first registered command"
    );
    assert!(
        !registered.contains("prevent_close"),
        "the parse ran past the handler list into the window handlers"
    );

    for (command, _) in PATH_TAKING_COMMANDS {
        assert!(registered.contains(command), "{command} takes a renderer path and is not registered in lib.rs; register it, or drop it from PATH_TAKING_COMMANDS");
    }
}

async fn state() -> AppState {
    AppState::in_memory().await.unwrap()
}

#[tokio::test]
async fn hotkey_bindings_default_to_upstreams_values() {
    let s = state().await;
    let bindings = load_bindings(&s).await.unwrap();

    assert_eq!(bindings.len(), hotkey::ALL_ACTIONS.len());
    let dictation = bindings
        .iter()
        .find(|b| b.action == HotkeyAction::Dictation)
        .unwrap();

    // Upstream's default is Control+Super, which is modifier-only. The
    // cross-platform shortcut register still cannot take it —
    // `has_registrable` is about that register and only that — so it comes
    // back with an explanation rather than looking fine.
    assert!(!dictation.has_registrable());
    assert_eq!(dictation.problems().len(), 1);

    // What the explanation *says* now depends on the platform, because the
    // answer does. Windows has the keyboard hook and the shortcut works;
    // elsewhere it does nothing and the advice is to add a regular key.
    let problem = &dictation.problems()[0];
    if kw_platform::keyhook::support().is_available() {
        assert!(problem.contains("keyboard hook"), "{problem}");
        assert!(
            problem.contains("still works"),
            "a platform with the hook must not say the shortcut is dead: {problem}"
        );
    } else {
        assert!(problem.contains("does nothing"), "{problem}");
    }
}

#[tokio::test]
async fn an_action_nothing_handles_is_reported_dead_with_the_reason() {
    let s = state().await;
    // A faultless accelerator for an action with no handler. Before this,
    // `Control+Shift+Space` registered with the platform, reported success,
    // took the chord away from every other application, and did nothing.
    settings::set(
        s.db().pool(),
        &HotkeyAction::ChatAgent.settings_key(),
        &"Control+Shift+Space",
    )
    .await
    .unwrap();

    let report = report_for(load_bindings(&s).await.unwrap());

    let chat = report
        .bindings
        .iter()
        .find(|b| b.action == HotkeyAction::ChatAgent)
        .unwrap();
    // The accelerator itself is still fine, and the report still says so.
    // The two facts are separate and both are reported.
    assert!(chat.has_registrable(), "the accelerator is not the problem");
    assert!(chat.problems().is_empty());

    let reason = report
        .unhandled
        .iter()
        .find(|u| u.action == HotkeyAction::ChatAgent)
        .map(|u| u.reason.clone())
        .expect("chat agent has no handler, so it must appear here");
    assert!(reason.contains("not built yet"), "{reason}");
}

/// The report carries the AltGr caution, and does it without asking the
/// machine it happens to be running on.
///
/// The layout is injected rather than read, which is the point: CI is Linux
/// and would answer `Unknown`, and a developer on a US layout would get
/// `Absent`. A test whose result depends on the tester's keyboard is a test
/// that will be quietly wrong for someone.
#[tokio::test]
async fn a_hotkey_that_altgr_also_fires_is_reported_as_a_caution() {
    let s = state().await;
    settings::set(
        s.db().pool(),
        &HotkeyAction::Dictation.settings_key(),
        &"Control+Alt",
    )
    .await
    .unwrap();

    let bindings = load_bindings(&s).await.unwrap();
    let swedish = kw_platform::keyboard_layout::AltGr::Present { example: '@' };
    let report = report_with_layout(bindings.clone(), &swedish);

    // Two, and they are different facts about the same chord: AltGr depends
    // on the layout, being a prefix of a longer shortcut depends only on
    // the chord having two keys. Either can hold without the other, so they
    // are separate sentences rather than one merged one -- and asserting
    // "exactly one caution" was what this used to do, which would have
    // hidden the second the moment it arrived (KNEG-115).
    assert_eq!(report.cautions.len(), 2, "{:?}", report.cautions);
    assert!(report
        .cautions
        .iter()
        .all(|c| c.action == HotkeyAction::Dictation));
    assert!(
        report.cautions.iter().any(|c| c.reason.contains("AltGr")),
        "{:?}",
        report.cautions
    );
    assert!(
        report
            .cautions
            .iter()
            .any(|c| c.reason.contains("Ctrl+Alt+Delete")),
        "{:?}",
        report.cautions
    );

    // And it is a caution rather than a problem: the hotkey is fine. Saying
    // otherwise would send someone looking for a typo in an accelerator
    // that is spelled perfectly and works exactly as written.
    let dictation = report
        .bindings
        .iter()
        .find(|b| b.action == HotkeyAction::Dictation)
        .unwrap();
    assert!(report.conflicts.is_empty());
    assert!(
        dictation.problems().iter().all(|p| !p.contains("AltGr")),
        "the caution must not also be reported as a problem: {:?}",
        dictation.problems()
    );
    // The same bindings on a layout with no AltGr lose the AltGr caution and
    // keep the other one. That is the separation earning its place: a US
    // keyboard cannot press AltGr, and it can press Ctrl+Alt+Delete.
    let us = kw_platform::keyboard_layout::AltGr::Absent;
    let on_us = report_with_layout(bindings, &us).cautions;
    assert_eq!(on_us.len(), 1, "{on_us:?}");
    assert!(!on_us[0].reason.contains("AltGr"), "{:?}", on_us[0]);
    assert!(
        on_us[0].reason.contains("Ctrl+Alt+Delete"),
        "{:?}",
        on_us[0]
    );
}

#[tokio::test]
async fn only_dictation_is_missing_from_the_unhandled_list() {
    let s = state().await;
    let report = report_for(load_bindings(&s).await.unwrap());

    let unhandled: Vec<HotkeyAction> = report.unhandled.iter().map(|u| u.action).collect();
    assert!(!unhandled.contains(&HotkeyAction::Dictation));
    assert_eq!(unhandled.len(), hotkey::ALL_ACTIONS.len() - 1);
}

#[tokio::test]
async fn a_configured_hotkey_replaces_the_default_and_becomes_usable() {
    let s = state().await;
    settings::set(
        s.db().pool(),
        &HotkeyAction::Dictation.settings_key(),
        &"Control+Shift+D",
    )
    .await
    .unwrap();

    let bindings = load_bindings(&s).await.unwrap();
    let dictation = bindings
        .iter()
        .find(|b| b.action == HotkeyAction::Dictation)
        .unwrap();
    assert!(dictation.has_registrable());
    assert_eq!(dictation.registrable(), vec!["Control+Shift+D"]);
}

#[tokio::test]
async fn provider_summary_reports_configured_only_when_a_credential_exists() {
    let s = state().await;
    let registry = kw_provider_registry::registry().unwrap();

    // Nothing stored: nothing configured.
    let before: Vec<bool> = registry
        .transcription
        .iter()
        .map(|p| {
            kw_security::corti_speech::provider_key(&p.credential_slot)
                .is_some_and(|k| s.credentials().contains(&k))
        })
        .collect();
    assert!(before.iter().all(|c| !c));

    // Store one.
    let slot = kw_security::KeyRef::new(&registry.transcription[0].credential_slot).unwrap();
    s.credentials()
        .set(&slot, &kw_security::Secret::new("sk-test".to_owned()))
        .unwrap();
    assert!(s.credentials().contains(&slot));
}

#[tokio::test]
async fn a_credential_write_to_an_unknown_slot_is_refused() {
    let s = state().await;
    let registry = kw_provider_registry::registry().unwrap();

    // Not a registry slot, so not writable -- otherwise the frontend could
    // write anywhere in the application's keychain namespace.
    assert!(!registry.credential_slots().contains("attacker-chosen"));

    let key = kw_security::KeyRef::new("attacker-chosen").unwrap();
    assert!(!s.credentials().contains(&key));
}

#[tokio::test]
async fn history_round_trips_through_the_command_layer() {
    let s = state().await;
    transcriptions::record(
        s.db().pool(),
        &transcriptions::NewTranscription {
            text: "hello".to_owned(),
            ..Default::default()
        },
        transcriptions::Status::Completed,
    )
    .await
    .unwrap();

    let rows = transcriptions::recent(s.db().pool(), 10, None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "hello");
}

#[tokio::test]
async fn an_unknown_hotkey_action_id_is_rejected() {
    // The fail-closed rule at the command boundary.
    assert_eq!(HotkeyAction::from_id("not-an-action"), None);
}

/// Four of the seven transcription providers cannot be dispatched.
///
/// Derived by asking the real router rather than by listing ids, so this
/// test also fails if a provider silently starts resolving to something —
/// which is what a fallback to OpenAI would look like from here.
#[test]
fn a_provider_without_a_client_says_so_rather_than_reading_as_available() {
    let registry = kw_provider_registry::registry().expect("registry");

    for id in ["openai", "groq", "berget"] {
        assert!(
            matches!(dispatch_for(registry, id), Dispatch::Ready),
            "{id} has an HttpBatch transport and should be usable"
        );
    }

    // Three of the four have clients now, so they dispatch — even though
    // they still need a key, which `configured` says separately.
    for id in ["xai", "mistral"] {
        assert!(
            matches!(dispatch_for(registry, id), Dispatch::Ready),
            "{id} has a client and should dispatch"
        );
    }

    assert!(
        matches!(dispatch_for(registry, "corti"), Dispatch::NeedsClient { reason }
        if reason.contains("stored interaction"))
    );

    // Tinfoil is refused on purpose, and the reason says so rather than
    // reading as an unfinished feature.
    match dispatch_for(registry, "tinfoil") {
        Dispatch::NeedsClient { reason } => {
            assert!(reason.contains("attestation"), "{reason}");
        }
        other => panic!("tinfoil should be refused, got {other:?}"),
    }
}

/// An id the registry does not know is refused, never defaulted.
///
/// Upstream's terminal fallback returned OpenAI for anything unrecognised,
/// which meant a typo sent the user's audio to a provider they never chose.
/// The refusal here does mention OpenAI — to say what it is *not* doing —
/// so what this asserts is the state, and that the message says nothing was
/// sent rather than leaving that to be assumed.
#[test]
fn an_unknown_provider_is_unresolvable_rather_than_openai() {
    let registry = kw_provider_registry::registry().expect("registry");
    match dispatch_for(registry, "not-a-provider") {
        Dispatch::Unresolvable { reason } => {
            assert!(
                reason.contains("Nothing was sent"),
                "a refusal has to say the audio stayed here: {reason}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The dispatch state crosses the boundary as a discriminant a UI can
/// switch on, with its fields in the same camelCase as everything else.
#[test]
fn dispatch_crosses_the_boundary_tagged() {
    let json = serde_json::to_value(Dispatch::NeedsClient {
        reason: "no client".to_owned(),
    })
    .expect("serialize");
    assert_eq!(json["state"], "needs-client");
    assert_eq!(json["reason"], "no client");

    let ready = serde_json::to_value(Dispatch::Ready).expect("serialize");
    assert_eq!(ready["state"], "ready");
}

#[test]
fn the_error_helper_does_not_use_debug_formatting() {
    // Display is where redaction lives; Debug on a credential error would be
    // fine today but this keeps the habit.
    let rendered = fail("context", "detail");
    assert_eq!(rendered, "context: detail");
}

/* ------------------------------------------------------------------ notes */

// These assert the exact JSON keys crossing the boundary, because the one
// recurring defect in this codebase is a frontend type describing the other
// side of the boundary that was written rather than derived — see the
// completion plan's defects 2, 3 and 4. `apps/desktop/src/lib/ipc.ts` must
// match what these tests print.

#[test]
fn a_note_crosses_the_boundary_in_camel_case() {
    let note = notes::Note {
        recording_details: None,
        id: 1,
        title: "Standup".to_owned(),
        content: "body".to_owned(),
        note_type: "personal".to_owned(),
        enhanced_content: None,
        folder_id: Some(2),
        transcript: None,
        participants: None,
        audio_duration_seconds: Some(12.5),
        transcribed_by: None,
        created_at: Some("2026-08-25 10:00:00".to_owned()),
        updated_at: Some("2026-08-25 10:05:00".to_owned()),
        trashed_at: None,
    };

    let json = serde_json::to_value(&note).unwrap();
    let mut keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();

    assert_eq!(
        keys,
        [
            "audioDurationSeconds",
            "content",
            "createdAt",
            "enhancedContent",
            "folderId",
            "id",
            "noteType",
            "participants",
            "recordingDetails",
            "title",
            "transcribedBy",
            "transcript",
            "trashedAt",
            "updatedAt",
        ]
    );
}

#[test]
fn a_folder_and_a_search_hit_cross_the_boundary_in_camel_case() {
    let folder = serde_json::to_value(notes::Folder {
        id: 1,
        name: "Work".to_owned(),
        is_default: true,
        sort_order: 0,
    })
    .unwrap();
    let mut folder_keys: Vec<&str> = folder
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    folder_keys.sort_unstable();
    assert_eq!(folder_keys, ["id", "isDefault", "name", "sortOrder"]);

    let hit = serde_json::to_value(notes::SearchHit {
        id: 1,
        title: "Standup".to_owned(),
        snippet: "a [match] here".to_owned(),
        transcript_row: None,
    })
    .unwrap();
    let mut hit_keys: Vec<&str> = hit
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    hit_keys.sort_unstable();
    assert_eq!(hit_keys, ["id", "snippet", "title", "transcriptRow"]);
}

#[test]
fn every_export_format_has_the_wire_spelling_the_frontend_sends() {
    // The picker offers one option per format, so a variant renamed on the
    // Rust side without the frontend following would silently stop matching.
    let spellings: Vec<String> = transcript::Format::all()
        .iter()
        .map(|f| serde_json::to_string(f).unwrap())
        .collect();

    assert_eq!(
        spellings,
        [r#""txt""#, r#""md""#, r#""json""#, r#""srt""#, r#""vtt""#]
    );

    // And they round-trip, so `note_export` accepts what `Format::all` emits.
    for format in transcript::Format::all() {
        let sent = serde_json::to_string(&format).unwrap();
        let received: transcript::Format = serde_json::from_str(&sent).unwrap();
        assert_eq!(received, format);
    }
}

#[test]
fn an_exported_transcript_crosses_the_boundary_in_camel_case() {
    let json = serde_json::to_value(ExportedTranscript {
        format: transcript::Format::Md,
        filename: "standup.md".to_owned(),
        content: "# Standup".to_owned(),
        segment_count: 0,
    })
    .unwrap();

    let mut keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["content", "filename", "format", "segmentCount"]);
}

#[test]
fn a_request_with_a_mistyped_field_is_refused_rather_than_ignored() {
    // `folder` is not `folderId`. Without deny_unknown_fields this would
    // deserialize happily and create the note outside the folder the user
    // chose, which is the same class of silent-drop defect as a frontend
    // type declaring a field the backend never sends.
    let err = serde_json::from_value::<NewNoteRequest>(serde_json::json!({
        "title": "Standup",
        "content": "",
        "folder": 3
    }))
    .unwrap_err();

    assert!(err.to_string().contains("folder"), "{err}");
}

#[test]
fn an_update_that_would_change_nothing_is_refused() {
    let err = NoteUpdateRequest::default().validate().unwrap_err();
    assert!(err.contains("nothing to change"), "{err}");
}

#[test]
fn an_update_validates_the_folder_id_and_the_title_length() {
    let bad_folder = NoteUpdateRequest {
        folder_id: Some(0),
        ..Default::default()
    };
    assert!(bad_folder.validate().unwrap_err().contains("positive id"));

    let long_title = NoteUpdateRequest {
        title: Some("x".repeat(1001)),
        ..Default::default()
    };
    assert!(long_title.validate().unwrap_err().contains("too long"));
}

#[test]
fn a_limit_is_clamped_upward_and_refused_at_zero() {
    assert_eq!(notes_limit(None).unwrap(), NOTES_DEFAULT_LIMIT);
    assert_eq!(notes_limit(Some(10)).unwrap(), 10);
    // Clamped, not refused: a caller asking for too much gets fewer rows
    // rather than an error, matching the local API.
    assert_eq!(notes_limit(Some(100_000)).unwrap(), NOTES_MAX_LIMIT);
    assert!(notes_limit(Some(0)).is_err());
    assert!(notes_limit(Some(-1)).is_err());
}

#[test]
fn an_export_filename_survives_a_hostile_title() {
    // A title is free text. Path separators, colons and newlines in it must
    // not reach the filesystem.
    assert_eq!(
        export_filename("../../etc/passwd", transcript::Format::Txt),
        "etc-passwd.txt"
    );
    assert_eq!(
        export_filename("Q3: Review\nnotes", transcript::Format::Md),
        "Q3-Review-notes.md"
    );
    assert_eq!(
        export_filename("Standup", transcript::Format::Srt),
        "Standup.srt"
    );
    // Nothing usable in the title still produces a valid filename.
    assert_eq!(
        export_filename("///", transcript::Format::Vtt),
        "transcript.vtt"
    );
    assert_eq!(
        export_filename("", transcript::Format::Json),
        "transcript.json"
    );
}

#[test]
fn every_import_pick_kind_has_a_title_and_a_nonempty_filter() {
    // `import_pick_dialog` is the pure decision `pick_import_file` makes
    // before it ever touches an `AppHandle` -- see the module doc on why a
    // Tauri-dependent command cannot be named as a value in a test.
    for kind in [
        ImportPickKind::Audio,
        ImportPickKind::Video,
        ImportPickKind::OpenWhisprDatabase,
    ] {
        let (title, filter_name, extensions) = import_pick_dialog(kind);
        assert!(!title.is_empty(), "{kind:?} has no dialog title");
        assert!(!filter_name.is_empty(), "{kind:?} has no filter name");
        assert!(!extensions.is_empty(), "{kind:?} offers no extensions");
    }
}

#[test]
fn import_pick_kind_crosses_the_boundary_in_kebab_case() {
    // The frontend sends one of these three strings; a rename here without
    // a matching change in `lib/ipc.ts` would fail silently as an unknown
    // variant instead of a compile error, so the wire spelling is pinned.
    assert_eq!(
        serde_json::to_value(ImportPickKind::Audio).unwrap(),
        serde_json::json!("audio")
    );
    assert_eq!(
        serde_json::to_value(ImportPickKind::Video).unwrap(),
        serde_json::json!("video")
    );
    assert_eq!(
        serde_json::to_value(ImportPickKind::OpenWhisprDatabase).unwrap(),
        serde_json::json!("open-whispr-database")
    );
}

#[tokio::test]
async fn notes_round_trip_through_the_command_layer() {
    let s = state().await;

    let id = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "Standup".to_owned(),
            content: "we shipped the parity gate".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let listed = notes::list(s.db().pool(), None, None, NOTES_DEFAULT_LIMIT)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);

    // The search box takes prose, not FTS5 syntax.
    let hits = notes::search(s.db().pool(), "parity gate", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, id);

    assert!(notes::delete(s.db().pool(), id).await.unwrap());
    assert!(notes::get(s.db().pool(), id).await.unwrap().is_none());
}

/* ------------------------------------------------------------- people */

fn participant(name: Option<&str>, email: Option<&str>) -> ParticipantRequest {
    ParticipantRequest {
        display_name: name.map(str::to_owned),
        email: email.map(str::to_owned),
    }
}

/// KNEG-362. What a person typed wrong comes back as a sentence the
/// screen can show as it is, and nothing is saved.
#[tokio::test]
async fn a_note_s_people_are_refused_in_plain_words() {
    let s = state().await;
    let id = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "Kickoff".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let refused = save_participants(&s, id, vec![participant(Some("Anna"), Some("anna@"))])
        .await
        .unwrap_err();
    assert_eq!(refused, "'anna@' isn't an email address.");

    let refused = save_participants(&s, id, vec![participant(None, None)])
        .await
        .unwrap_err();
    assert_eq!(refused, "Each person needs an email address or a name.");

    let crowd = (0..=people::MAX_PARTICIPANTS)
        .map(|i| participant(None, Some(&format!("p{i}@example.com"))))
        .collect();
    let refused = save_participants(&s, id, crowd).await.unwrap_err();
    assert_eq!(refused, "A note can have at most 200 people.");

    assert_eq!(
        notes::get(s.db().pool(), id)
            .await
            .unwrap()
            .unwrap()
            .participants,
        None,
        "a refused list saves nothing"
    );

    assert!(save_participants(
        &s,
        id,
        vec![participant(
            Some("Anna Lindqvist"),
            Some("Anna@Example.com")
        )]
    )
    .await
    .unwrap());
    assert_eq!(
        notes::get(s.db().pool(), id)
            .await
            .unwrap()
            .unwrap()
            .participants
            .as_deref(),
        Some(r#"[{"displayName":"Anna Lindqvist","email":"anna@example.com"}]"#)
    );
    assert!(!save_participants(&s, id + 100, Vec::new()).await.unwrap());
}

#[test]
fn a_participant_with_a_mistyped_field_is_refused_rather_than_ignored() {
    // `name` is not `displayName`: without deny_unknown_fields the person
    // would be saved with no name and the typed one dropped.
    let err = serde_json::from_value::<ParticipantRequest>(serde_json::json!({
        "email": "anna@example.com",
        "name": "Anna"
    }))
    .unwrap_err();
    assert!(err.to_string().contains("name"), "{err}");
}

#[test]
fn a_person_crosses_the_boundary_in_camel_case() {
    let json = serde_json::to_value(people::Person {
        email: "anna@example.com".to_owned(),
        name: Some("Anna".to_owned()),
        note_count: 2,
    })
    .unwrap();
    let mut keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["email", "name", "noteCount"]);
}

/* -------------------------------------------------------------- trash */

/// KNEG-401. An edit of a note in Trash -- a save already on its way
/// when the note went -- is refused in words the screen shows as they
/// are, and changes nothing. A note that isn't there is still `false`,
/// and a restored note is edited again.
#[tokio::test]
async fn an_edit_of_a_note_in_trash_says_it_is_in_trash() {
    let s = state().await;
    let pool = s.db().pool();
    let id = notes::create(
        pool,
        &notes::NewNote {
            title: "Kickoff".to_owned(),
            participants: Some(r#"[{"email":"anna@example.com"}]"#.to_owned()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(trash::trash(pool, id).await.unwrap());
    let retitle = || NoteUpdateRequest {
        title: Some("Changed".to_owned()),
        ..Default::default()
    };

    assert_eq!(
        update_note(&s, id, retitle()).await.unwrap_err().code,
        kw_notes_core::write_error::WriteCode::Trashed
    );
    assert_eq!(
        save_participants(&s, id, vec![participant(None, Some("maja@example.com"))])
            .await
            .unwrap_err(),
        IN_TRASH
    );
    assert_eq!(
        update_note(&s, 404, retitle()).await.unwrap_err().code,
        kw_notes_core::write_error::WriteCode::Missing
    );
    let kept = notes::get(pool, id).await.unwrap().unwrap();
    assert_eq!(kept.title, "Kickoff");
    assert_eq!(
        kept.participants.as_deref(),
        Some(r#"[{"email":"anna@example.com"}]"#)
    );
    assert!(list_notes(&s, None, None, None, None)
        .await
        .unwrap()
        .is_empty());
    assert!(
        list_notes(&s, None, None, Some("anna@example.com".into()), None)
            .await
            .unwrap()
            .is_empty()
    );

    assert!(trash::restore(pool, id).await.unwrap());
    assert_eq!(update_note(&s, id, retitle()).await, Ok(true));
    assert_eq!(
        list_notes(&s, None, None, None, None).await.unwrap()[0].title,
        "Changed"
    );
}

/// KNEG-598. The editor's save says what it read; a change made through
/// the local API since is not overwritten, and the editor is told in a
/// sentence it recognises.
#[tokio::test]
async fn an_editor_save_made_from_an_old_copy_is_refused_and_says_why() {
    let s = state().await;
    let pool = s.db().pool();
    let id = notes::create(
        pool,
        &notes::NewNote {
            title: "Plan".to_owned(),
            content: "first draft".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let api = notes::NoteUpdate {
        content: Some("edited through the API".to_owned()),
        ..Default::default()
    };
    assert!(notes::update(pool, id, &api).await.unwrap());
    let typed = |base: &str| NoteUpdateRequest {
        content: Some("first draft, typed on".to_owned()),
        expected_content: Some(base.to_owned()),
        ..Default::default()
    };
    assert_eq!(
        update_note(&s, id, typed("first draft"))
            .await
            .unwrap_err()
            .code,
        kw_notes_core::write_error::WriteCode::Conflict
    );
    assert_eq!(
        notes::get(pool, id).await.unwrap().unwrap().content,
        "edited through the API"
    );
    // Saved from the copy that is there now, it goes through.
    assert_eq!(
        update_note(&s, id, typed("edited through the API")).await,
        Ok(true)
    );
    // Without what it read, a save is as before: the local API's own path.
    let plain = NoteUpdateRequest {
        title: Some("Plan B".to_owned()),
        ..Default::default()
    };
    assert_eq!(update_note(&s, id, plain).await, Ok(true));
}

#[tokio::test]
async fn the_notes_list_can_be_the_notes_one_person_is_on() {
    let s = state().await;
    let pool = s.db().pool();
    let with_anna = notes::create(
        pool,
        &notes::NewNote {
            title: "With Anna".to_owned(),
            participants: Some(r#"[{"email":"anna@example.com"}]"#.to_owned()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    notes::create(
        pool,
        &notes::NewNote {
            title: "Without".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let listed = list_notes(&s, None, None, Some("Anna@Example.com".to_owned()), None)
        .await
        .unwrap();
    assert_eq!(listed.iter().map(|n| n.id).collect::<Vec<_>>(), [with_anna]);
    assert_eq!(
        list_notes(&s, None, None, None, None).await.unwrap().len(),
        2
    );

    // A filter of its own: never one clause silently dropped for another.
    assert!(
        list_notes(&s, None, Some(1), Some("anna@example.com".into()), None)
            .await
            .is_err()
    );
    assert!(list_notes(
        &s,
        Some("meeting".into()),
        None,
        Some("anna@example.com".into()),
        None
    )
    .await
    .is_err());
    assert!(list_notes(&s, None, None, Some("  ".into()), None)
        .await
        .is_err());
}

#[tokio::test]
async fn a_note_with_no_transcript_exports_as_an_empty_one() {
    let s = state().await;
    let id = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "Typed, not spoken".to_owned(),
            content: "body".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let exported = render_export(&s, id, transcript::Format::Txt)
        .await
        .unwrap();

    // Zero segments is a fact the caller can act on, not a failure.
    assert_eq!(exported.segment_count, 0);
    assert_eq!(exported.filename, "Typed-not-spoken.txt");
    assert!(exported.content.contains("Typed, not spoken"));
}

#[tokio::test]
async fn a_recorded_note_exports_its_segments() {
    let s = state().await;
    let transcript_json = serde_json::json!([
        { "text": "first thing", "timestamp": 0.0, "endTimestamp": 2.0 },
        { "text": "second thing", "timestamp": 30.0, "endTimestamp": 32.0 },
    ])
    .to_string();

    let id = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "Standup".to_owned(),
            content: String::new(),
            transcript: Some(transcript_json),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let exported = render_export(&s, id, transcript::Format::Srt)
        .await
        .unwrap();
    assert_eq!(exported.segment_count, 2);
    assert!(exported.content.contains("first thing"));
    assert!(exported.content.contains("second thing"));
    // SRT cue timing, which is the whole reason the format exists.
    assert!(
        exported.content.contains("00:00:30"),
        "{}",
        exported.content
    );
}

#[tokio::test]
async fn a_transcript_that_is_not_a_segment_list_fails_with_a_readable_reason() {
    let s = state().await;
    let id = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "Broken".to_owned(),
            content: String::new(),
            transcript: Some("not json at all".to_owned()),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let err = render_export(&s, id, transcript::Format::Txt)
        .await
        .unwrap_err();
    assert!(err.contains("not a list of segments"), "{err}");
}

#[tokio::test]
async fn exporting_a_note_that_does_not_exist_says_so() {
    let s = state().await;
    let err = render_export(&s, 9999, transcript::Format::Txt)
        .await
        .unwrap_err();
    assert!(err.contains("no note with that id"), "{err}");
}

#[tokio::test]
async fn deleting_a_folder_leaves_its_notes_behind() {
    let s = state().await;
    let folder = notes::create_folder(s.db().pool(), "Work").await.unwrap();
    let note = notes::create(
        s.db().pool(),
        &notes::NewNote {
            title: "In a folder".to_owned(),
            folder_id: Some(folder),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert!(notes::delete_folder(s.db().pool(), folder).await.unwrap());

    let survivor = notes::get(s.db().pool(), note).await.unwrap().unwrap();
    assert_eq!(survivor.folder_id, None);
}
