use super::*;

fn at() -> DateTime<Utc> {
    parse_instant("2026-11-11T12:00:00Z").unwrap()
}

async fn reader_event(
    db: &Db,
    provider: CalendarProvider,
    calendar: &str,
    id: &str,
    start: DateTime<Utc>,
    solo: bool,
) -> String {
    let id = events_repo::row_id(provider.wire_str(), calendar, id);
    events_repo::upsert_event(
        db.pool(),
        &events_repo::EventRow {
            id: id.clone(),
            calendar_id: calendar.into(),
            provider: provider.wire_str(),
            summary: Some(id.clone()),
            start_time: start.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            end_time: (start + chrono::Duration::hours(1))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            is_all_day: false,
            status: "confirmed".into(),
            owner_response: Some("accepted".into()),
            hangout_link: (!solo).then(|| "https://example.test/meeting".into()),
            conference_data: None,
            organizer_email: None,
            attendees: vec![],
        },
    )
    .await
    .unwrap();
    id
}

async fn reader_account(runtime: &CalendarRuntime, provider: CalendarProvider, calendar: &str) {
    settings::set(
        runtime.db.pool(),
        account_key(provider),
        &"reader@example.com",
    )
    .await
    .unwrap();
    seed_snapshot_calendar(&runtime.db, provider, calendar, "reader@example.com").await;
    runtime
        .prepare_snapshot(provider, "reader@example.com")
        .await
        .unwrap();
}

#[tokio::test]
async fn calendar_upcoming_merges_providers_caps_and_reports_both_freshness_records() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    let empty = upcoming_at(&db, at(), 5).await.unwrap();
    assert_eq!(empty.providers.len(), 2);
    assert!(empty
        .providers
        .iter()
        .all(|p| !p.connected && p.selected_calendars == 0 && p.last_attempt_at.is_none()));
    for provider in PROVIDERS {
        reader_account(&runtime, provider, "primary").await;
    }
    let earlier = reader_event(
        &db,
        CalendarProvider::Microsoft,
        "primary",
        "running",
        at() - chrono::Duration::minutes(10),
        false,
    )
    .await;
    let later = reader_event(
        &db,
        CalendarProvider::Google,
        "primary",
        "later",
        at() + chrono::Duration::hours(2),
        false,
    )
    .await;
    reader_event(&db, CalendarProvider::Google, "primary", "solo", at(), true).await;
    let upcoming = upcoming_at(&db, at(), 1).await.unwrap();
    assert_eq!(upcoming.events.len(), 1);
    assert_eq!(upcoming.events[0].id, earlier);
    assert_eq!(upcoming.events[0].provider, CalendarProvider::Microsoft);
    assert_eq!(upcoming.events[0].start, "2026-11-11T11:50:00Z");
    assert!(upcoming.has_more);
    let all = upcoming_at(&db, at(), 20).await.unwrap();
    assert_eq!(
        all.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        [earlier, later]
    );
    assert!(!all.has_more);
    assert!(all
        .providers
        .iter()
        .all(|p| p.connected && p.selected_calendars == 1 && p.last_attempt_at.is_some()));
    for limit in [0, 21] {
        assert!(upcoming_at(&db, at(), limit).await.is_err());
    }
    runtime
        .disconnect(CalendarProvider::Microsoft)
        .await
        .unwrap();
    let one_connected = upcoming_at(&db, at(), 5).await.unwrap();
    assert!(one_connected.providers[0].connected);
    assert!(!one_connected.providers[1].connected);
}

#[tokio::test]
async fn calendar_candidates_preserve_solo_choices_and_never_break_a_meeting_tie() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    reader_account(&runtime, CalendarProvider::Google, "g").await;
    reader_account(&runtime, CalendarProvider::Microsoft, "m").await;
    let solo = reader_event(&db, CalendarProvider::Google, "g", "solo", at(), true).await;
    let candidates = candidates_at(&db, at()).await.unwrap();
    assert_eq!(candidates.events[0].id, solo);
    assert!(!candidates.events[0].meeting_like);
    assert!(candidates.auto.is_none());
    let meeting = reader_event(
        &db,
        CalendarProvider::Google,
        "g",
        "meeting",
        at() + chrono::Duration::minutes(10),
        false,
    )
    .await;
    sqlx::query("UPDATE calendar_events SET owner_response = 'needsAction' WHERE id = ?")
        .bind(&meeting)
        .execute(db.pool())
        .await
        .unwrap();
    let pending = candidates_at(&db, at()).await.unwrap();
    assert!(pending.auto.is_none());
    assert!(pending.events.iter().any(|event| event.id == meeting));
    sqlx::query("UPDATE calendar_events SET owner_response = 'accepted' WHERE id = ?")
        .bind(&meeting)
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(candidates_at(&db, at()).await.unwrap().auto, Some(meeting));
    reader_event(
        &db,
        CalendarProvider::Microsoft,
        "m",
        "overlap",
        at(),
        false,
    )
    .await;
    let candidates = candidates_at(&db, at()).await.unwrap();
    assert_eq!(candidates.events.len(), 3);
    assert!(candidates.auto.is_none());
    reader_event(
        &db,
        CalendarProvider::Google,
        "g",
        "too-late",
        at() + chrono::Duration::seconds(601),
        false,
    )
    .await;
    assert_eq!(calendar_events_at(&db, at()).await.unwrap().len(), 3);
}

#[tokio::test]
async fn calendar_readers_gate_legacy_unbound_accounts_and_hide_other_calendars() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    for provider in PROVIDERS {
        // Legacy imported credentials can be present without a client binding.
        settings::set(db.pool(), account_key(provider), &"reader@example.com")
            .await
            .unwrap();
        let key = credentials::token_ref_for(provider.kind(), "reader@example.com").unwrap();
        let unbound = Secret::new(
            serde_json::json!({
                "access_token": "fixture-access", "refresh_token": "fixture-refresh"
            })
            .to_string(),
        );
        runtime.credentials.set(&key, &unbound).unwrap();
        assert!(
            credentials::bundle_client_id(runtime.credentials.as_ref(), &key)
                .unwrap()
                .is_none()
        );
        tokens_repo::upsert(
            db.pool(),
            provider.kind(),
            "reader@example.com",
            key.slot(),
            now_epoch() + 3600,
            "scope",
        )
        .await
        .unwrap();
        seed_snapshot_calendar(&db, provider, "selected", "reader@example.com").await;
        reader_event(&db, provider, "selected", "legacy", at(), false).await;
        let legacy = SyncRecord {
            at: at().to_rfc3339(),
            // Pre-upgrade settings could also contain a complete-looking
            // marker. It cannot authenticate an imported cache.
            account: Some("reader@example.com".into()),
            snapshot_version: 1,
            last_success_at: None,
            outcome: sync_failure(CalendarProblem::Network),
        };
        settings::set(db.pool(), last_sync_key(provider), &legacy)
            .await
            .unwrap();
        let status = provider_status(&db, runtime.credentials.as_ref(), provider)
            .await
            .unwrap();
        let account = status.account.unwrap();
        assert!(account.calendars.is_empty());
        assert!(account.last_sync.is_none());
    }
    assert!(upcoming_at(&db, at(), 5).await.unwrap().events.is_empty());
    assert!(candidates_at(&db, at()).await.unwrap().events.is_empty());
    for provider in PROVIDERS {
        runtime
            .prepare_snapshot(provider, "reader@example.com")
            .await
            .unwrap();
        reader_event(&db, provider, "selected", "new", at(), false).await;
        seed_snapshot_calendar(&db, provider, "deselected", "reader@example.com").await;
        reader_event(&db, provider, "deselected", "hidden", at(), false).await;
        calendars_repo::set_selected(db.pool(), provider.kind(), "deselected", false)
            .await
            .unwrap();
        seed_snapshot_calendar(&db, provider, "other", "other@example.com").await;
        reader_event(&db, provider, "other", "foreign", at(), false).await;
    }
    let events = calendar_events_at(&db, at()).await.unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|e| e.row.id.ends_with(":new")));
    assert_eq!(upcoming_at(&db, at(), 5).await.unwrap().events.len(), 2);
    // A version-one marker bound to another account still cannot open the gate
    // or disclose that account's success/outcome in freshness.
    settings::set(
        db.pool(),
        account_key(CalendarProvider::Google),
        &"other@example.com",
    )
    .await
    .unwrap();
    let upcoming = upcoming_at(&db, at(), 5).await.unwrap();
    assert_eq!(upcoming.events.len(), 1);
    assert!(upcoming.providers[0].last_attempt_at.is_none());
    assert!(upcoming.providers[0].last_success_at.is_none());
    assert!(upcoming.providers[0].last_outcome.is_none());
}

#[test]
fn calendar_freshness_clock_table() {
    for (memory, persisted, expected) in [
        (None, None, false),
        (Some(299), None, true),
        (Some(300), None, false),
        (None, Some(-299), true),
        (None, Some(-300), false),
        (Some(301), Some(-10), true),
        (Some(10), Some(-301), true),
        (None, Some(1), false),
        (Some(10), Some(1), true),
        (Some(300), Some(-300), false),
    ] {
        assert_eq!(
            is_fresh(
                memory.map(Duration::from_secs),
                persisted.map(|s| at() + chrono::Duration::seconds(s)),
                at()
            ),
            expected
        );
    }
    assert!(!is_fresh(None, parse_instant("unparseable"), at()));
}

#[tokio::test]
async fn calendar_throttle_skips_are_local_and_manual_attempts_ignore_freshness() {
    let db = Db::open_in_memory().await.unwrap();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = count.clone();
    let runtime = snapshot_runtime(&db).with_notifier(Arc::new(move || {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    let result = runtime.sync_if_stale().await.unwrap();
    assert!(result
        .iter()
        .all(|p| p.skipped == Some(SyncSkip::NotConnected)));
    settings::set(
        db.pool(),
        account_key(CalendarProvider::Google),
        &"reader@example.com",
    )
    .await
    .unwrap();
    assert_eq!(
        runtime.sync_if_stale().await.unwrap()[0].skipped,
        Some(SyncSkip::NoSelectedCalendars)
    );
    reader_account(&runtime, CalendarProvider::Google, "primary").await;
    let result = runtime.sync_if_stale().await.unwrap();
    assert_eq!(result[0].skipped, Some(SyncSkip::Fresh));
    let guard = runtime
        .control(CalendarProvider::Google)
        .acquire(CalendarOperation::Connecting)
        .unwrap();
    assert_eq!(
        runtime.sync_if_stale().await.unwrap()[0].skipped,
        Some(SyncSkip::Busy)
    );
    drop(guard);
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(runtime
        .control(CalendarProvider::Google)
        .attempt_clock()
        .is_none());
    // No token row exists: this attempt terminates locally, yet must start
    // the monotonic throttle and emit exactly once despite persisted freshness.
    runtime.sync(CalendarProvider::Google).await.unwrap();
    assert!(runtime
        .control(CalendarProvider::Google)
        .attempt_clock()
        .is_some());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        runtime.sync_if_stale().await.unwrap()[0].skipped,
        Some(SyncSkip::Fresh)
    );
    // Force a stale retry using injected clocks, still with no usable token.
    *runtime.control(CalendarProvider::Google).attempt_clock() = None;
    settings::remove(db.pool(), last_sync_key(CalendarProvider::Google))
        .await
        .unwrap();
    let result = runtime.sync_if_stale().await.unwrap();
    assert!(result[0].outcome.is_some());
    assert!(result[0].skipped.is_none());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
    // Readers remain usable while the provider operation guard is held and
    // never notify: neither they nor freshness reads are sync triggers.
    let _guard = runtime
        .control(CalendarProvider::Google)
        .acquire(CalendarOperation::Syncing)
        .unwrap();
    upcoming_at(&db, at(), 5).await.unwrap();
    candidates_at(&db, at()).await.unwrap();
    calendar_events_at(&db, at()).await.unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn calendar_notifier_counts_runtime_operations_on_success_and_failure() {
    let db = Db::open_in_memory().await.unwrap();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = count.clone();
    let runtime = snapshot_runtime(&db).with_notifier(Arc::new(move || {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    let provider = CalendarProvider::Google;
    runtime.disconnect(provider).await.unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Invalid cleanup data fails before browser/network construction.
    settings::set(db.pool(), cleanup_key(provider), &vec!["pending"])
        .await
        .unwrap();
    sqlx::query("DROP TABLE google_calendar_tokens")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(matches!(
        runtime.connect(provider).await.unwrap(),
        ConnectOutcome::Failed { .. }
    ));
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(runtime
        .remove_leftover(provider, "leftover@example.com")
        .await
        .is_err());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 3);
    runtime.sync(provider).await.unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert!(runtime.control(provider).attempt_clock().is_some());
}

fn grant_tokens(access: &str) -> kw_calendar_core::TokenSet {
    kw_calendar_core::TokenSet {
        access_token: Secret::new(access.to_owned()),
        refresh_token: Some(Secret::new("refresh-fixture".into())),
        expires_at: now_epoch() + 3600,
        scope: "scope".into(),
    }
}

#[derive(Debug, Default)]
struct ControlledCredentials {
    memory: kw_security::MemoryCredentialStore,
    fail_delete: std::sync::atomic::AtomicBool,
    fail_set_at: std::sync::atomic::AtomicUsize,
    sets: std::sync::atomic::AtomicUsize,
}

impl CredentialStore for ControlledCredentials {
    fn get(&self, key: &KeyRef) -> Result<Secret, kw_security::CredentialError> {
        self.memory.get(key)
    }
    fn set(&self, key: &KeyRef, secret: &Secret) -> Result<(), kw_security::CredentialError> {
        let count = self.sets.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if self.fail_set_at.load(std::sync::atomic::Ordering::SeqCst) == count {
            return Err(kw_security::CredentialError::Backend(
                "private-store-error".into(),
            ));
        }
        self.memory.set(key, secret)
    }
    fn delete(&self, key: &KeyRef) -> Result<(), kw_security::CredentialError> {
        if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(kw_security::CredentialError::Backend(
                "private-store-error".into(),
            ));
        }
        self.memory.delete(key)
    }
}

fn grant_calendars(provider: CalendarProvider, email: &str) -> GrantCalendars {
    match provider {
        CalendarProvider::Google => GrantCalendars::Google(vec![google::CalendarListEntry {
            id: email.into(),
            summary: email.into(),
            description: None,
            background_color: None,
            is_primary: true,
            selected: true,
        }]),
        CalendarProvider::Microsoft => {
            GrantCalendars::Microsoft(vec![microsoft::CalendarListEntry {
                id: email.into(),
                summary: email.into(),
                background_color: None,
                is_primary: true,
                owner_email: Some(email.into()),
            }])
        }
    }
}

async fn lifecycle_runtime() -> (CalendarRuntime, Arc<ControlledCredentials>) {
    let db = Db::open_in_memory().await.unwrap();
    let creds = Arc::new(ControlledCredentials::default());
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        write_client_id(&db, provider, Some("client".into()))
            .await
            .unwrap();
    }
    (
        CalendarRuntime::new(db, creds.clone(), NetworkPolicy::new().unwrap()),
        creds,
    )
}

async fn install(
    runtime: &CalendarRuntime,
    provider: CalendarProvider,
    email: &str,
    access: &str,
) -> Result<ConnectOutcome, CalendarProblem> {
    runtime
        .install_grant(
            provider,
            email,
            &grant_tokens(access),
            "client",
            &grant_calendars(provider, email),
        )
        .await
}

async fn seed_import(
    runtime: &CalendarRuntime,
    provider: CalendarProvider,
    email: &str,
    name: &str,
) {
    let slot = KeyRef::new(name).unwrap();
    runtime
        .credentials
        .set(
            &slot,
            &credentials::grant_secret(&grant_tokens("imported-access"), "client").unwrap(),
        )
        .unwrap();
    tokens_repo::upsert(
        runtime.db.pool(),
        provider.kind(),
        email,
        name,
        now_epoch() + 3600,
        "scope",
    )
    .await
    .unwrap();
    seed_snapshot_calendar(&runtime.db, provider, email, email).await;
}

#[tokio::test]
async fn calendar_provider_guards_are_independent_in_both_directions() {
    let (runtime, _) = lifecycle_runtime().await;
    for (held, other) in [
        (CalendarProvider::Google, CalendarProvider::Microsoft),
        (CalendarProvider::Microsoft, CalendarProvider::Google),
    ] {
        let _guard = runtime
            .control(held)
            .acquire(CalendarOperation::Syncing)
            .unwrap();
        assert!(runtime
            .sync(held)
            .await
            .unwrap_err()
            .contains("already in progress"));
        assert!(runtime.disconnect(held).await.is_err());
        assert!(runtime.remove_leftover(held, "none").await.is_err());
        assert_eq!(
            runtime.sync(other).await.unwrap_err(),
            format!("no {} account is connected", other.name())
        );
        assert!(
            settings::get::<SyncRecord>(runtime.db.pool(), last_sync_key(other))
                .await
                .unwrap()
                .is_none()
        );
        runtime.disconnect(other).await.unwrap();
    }
}

#[tokio::test]
async fn calendar_cancel_and_failed_browser_keep_the_previous_connection() {
    for browser_ok in [true, false] {
        let (mut runtime, creds) = lifecycle_runtime().await;
        let provider = CalendarProvider::Google;
        install(&runtime, provider, "old@example.com", "old-access")
            .await
            .unwrap();
        let slot = credentials::token_ref_for(provider.kind(), "old@example.com").unwrap();
        let before = creds.get(&slot).unwrap();
        runtime.browser_opener = Some(if browser_ok {
            |_| Ok(())
        } else {
            |_| Err(std::io::Error::other("browser unavailable"))
        });
        let task = async {
            let (outcome, ()) = tokio::join!(runtime.connect(provider), async {
                loop {
                    if let Some(pending) = runtime.control(provider).state().pending_sign_in.clone()
                    {
                        assert_eq!(pending.browser_opened, browser_ok);
                        assert!(pending
                            .authorize_url
                            .starts_with("https://accounts.google.com/"));
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                assert!(matches!(
                    runtime.control(provider).state().operation,
                    CalendarOperation::Connecting
                ));
                assert!(runtime.connect(provider).await.is_err());
                runtime.cancel_connect(provider);
            });
            outcome.unwrap()
        };
        let outcome = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            ConnectOutcome::Failed {
                problem: CalendarProblem::Cancelled
            }
        ));
        assert_eq!(
            runtime
                .read_previous_account(provider)
                .await
                .unwrap()
                .as_deref(),
            Some("old@example.com")
        );
        assert_eq!(creds.get(&slot).unwrap().expose(), before.expose());
        assert_eq!(
            tokens_repo::list(runtime.db.pool(), provider.kind())
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            calendars_repo::list_calendars(runtime.db.pool(), provider.kind(), "old@example.com")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(runtime.control(provider).state().pending_sign_in.is_none());
        assert!(matches!(
            runtime.control(provider).state().operation,
            CalendarOperation::Idle
        ));
        runtime.cancel_connect(provider); // idempotent without an active flow
    }
}

#[tokio::test]
async fn calendar_connection_requires_approval_of_the_returned_identity() {
    let (mut runtime, _) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    assert!(matches!(
        runtime
            .confirm_account_identity(provider, "first@example.com")
            .await,
        Err(CalendarProblem::Cancelled)
    ));
    install(&runtime, provider, "current@example.com", "current-token")
        .await
        .unwrap();
    assert!(runtime
        .confirm_account_identity(provider, "CURRENT@example.com")
        .await
        .is_ok());
    for consent in [false, true] {
        runtime.confirm_account = Some(Arc::new(move |previous, new| {
            assert_eq!(previous, Some("current@example.com"));
            assert_eq!(new, "other@example.com");
            let (send, receive) = tokio::sync::oneshot::channel();
            let _ = send.send(consent);
            receive
        }));
        assert_eq!(
            runtime
                .confirm_account_identity(provider, "other@example.com")
                .await
                .is_ok(),
            consent
        );
        assert_eq!(
            runtime
                .read_previous_account(provider)
                .await
                .unwrap()
                .as_deref(),
            Some("current@example.com")
        );
    }
}

#[tokio::test]
async fn calendar_replacement_commit_failure_keeps_all_previous_state() {
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        let (runtime, creds) = lifecycle_runtime().await;
        install(&runtime, provider, "old@example.com", "old-access")
            .await
            .unwrap();
        seed_snapshot_calendar(&runtime.db, provider, "with-event", "old@example.com").await;
        let old_slot = credentials::token_ref_for(provider.kind(), "old@example.com").unwrap();
        let before = creds.get(&old_slot).unwrap();
        settings::set(runtime.db.pool(), last_sync_key(provider), &"old-record")
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER refuse_account BEFORE INSERT ON settings WHEN NEW.key LIKE 'calendar.%.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
        assert_eq!(
            install(&runtime, provider, "new@example.com", "new-access")
                .await
                .unwrap_err(),
            CalendarProblem::Storage
        );
        assert_eq!(
            runtime
                .read_previous_account(provider)
                .await
                .unwrap()
                .as_deref(),
            Some("old@example.com")
        );
        assert_eq!(creds.get(&old_slot).unwrap().expose(), before.expose());
        assert!(!creds
            .contains(&credentials::token_ref_for(provider.kind(), "new@example.com").unwrap()));
        assert!(
            tokens_repo::read(runtime.db.pool(), provider.kind(), "new@example.com")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            calendars_repo::list_calendars(runtime.db.pool(), provider.kind(), "old@example.com")
                .await
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            events_repo::count_events(runtime.db.pool(), provider.wire_str(), "with-event")
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            settings::get::<String>(runtime.db.pool(), last_sync_key(provider))
                .await
                .unwrap()
                .as_deref(),
            Some("old-record")
        );
        assert!(runtime.cleanup_refs(provider).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn calendar_same_account_restore_and_restore_failure_have_defined_states() {
    for restore_fails in [false, true] {
        let (runtime, creds) = lifecycle_runtime().await;
        let provider = CalendarProvider::Google;
        install(&runtime, provider, "same@example.com", "old-access")
            .await
            .unwrap();
        let slot = credentials::token_ref_for(provider.kind(), "same@example.com").unwrap();
        let old = creds.get(&slot).unwrap();
        if restore_fails {
            creds.fail_set_at.store(
                creds.sets.load(std::sync::atomic::Ordering::SeqCst) + 2,
                std::sync::atomic::Ordering::SeqCst,
            );
        }
        sqlx::query("CREATE TRIGGER refuse_account BEFORE INSERT ON settings WHEN NEW.key LIKE 'calendar.%.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
        let problem = install(&runtime, provider, "same@example.com", "new-access")
            .await
            .unwrap_err();
        if restore_fails {
            assert_eq!(problem, CalendarProblem::ReconnectRequired);
            assert!(!creds.contains(&slot));
            assert_eq!(
                token_status(
                    &runtime.db,
                    creds.as_ref(),
                    provider.kind(),
                    "same@example.com"
                )
                .await
                .unwrap(),
                TokenStatus::Missing
            );
        } else {
            assert_eq!(problem, CalendarProblem::Storage);
            assert_eq!(creds.get(&slot).unwrap().expose(), old.expose());
        }
        assert_eq!(
            runtime
                .read_previous_account(provider)
                .await
                .unwrap()
                .as_deref(),
            Some("same@example.com")
        );
    }
}

#[tokio::test]
async fn calendar_leftover_restore_failure_does_not_require_active_account_reconnect() {
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        for (bundle_present, restore_fails, delete_fails) in [
            (true, false, false),
            (true, true, false),
            (true, true, true),
            (false, false, false),
            (false, false, true),
        ] {
            let (runtime, creds) = lifecycle_runtime().await;
            install(&runtime, provider, "active@example.com", "active-access")
                .await
                .unwrap();
            let active_slot =
                credentials::token_ref_for(provider.kind(), "active@example.com").unwrap();
            let active = creds.get(&active_slot).unwrap();
            let slot = credentials::token_ref_for(provider.kind(), "leftover@example.com").unwrap();
            seed_import(&runtime, provider, "leftover@example.com", slot.slot()).await;
            let leftover = creds.get(&slot).unwrap();
            if !bundle_present {
                creds.delete(&slot).unwrap();
            }
            if restore_fails {
                creds.fail_set_at.store(
                    creds.sets.load(std::sync::atomic::Ordering::SeqCst) + 2,
                    std::sync::atomic::Ordering::SeqCst,
                );
            }
            creds
                .fail_delete
                .store(delete_fails, std::sync::atomic::Ordering::SeqCst);
            sqlx::query("CREATE TRIGGER refuse_account BEFORE INSERT ON settings WHEN NEW.key LIKE 'calendar.%.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
            assert_eq!(
                install(
                    &runtime,
                    provider,
                    "leftover@example.com",
                    "replacement-access"
                )
                .await
                .unwrap_err(),
                CalendarProblem::Storage
            );
            assert_eq!(
                runtime
                    .read_previous_account(provider)
                    .await
                    .unwrap()
                    .as_deref(),
                Some("active@example.com")
            );
            assert_eq!(creds.get(&active_slot).unwrap().expose(), active.expose());
            assert!(
                tokens_repo::read(runtime.db.pool(), provider.kind(), "leftover@example.com")
                    .await
                    .unwrap()
                    .is_some()
            );
            if bundle_present && !restore_fails {
                assert_eq!(creds.get(&slot).unwrap().expose(), leftover.expose());
            } else {
                assert_eq!(creds.contains(&slot), delete_fails);
            }
            assert_eq!(
                runtime.cleanup_refs(provider).await.unwrap(),
                if delete_fails {
                    vec![slot.slot().to_owned()]
                } else {
                    vec![]
                }
            );
            // Even a queued failed undo cannot delete a still-referenced slot.
            creds
                .fail_delete
                .store(false, std::sync::atomic::Ordering::SeqCst);
            runtime.process_cleanup(provider).await.unwrap();
            if delete_fails {
                assert!(creds.contains(&slot));
            }
        }
    }
}

#[tokio::test]
async fn calendar_cleanup_survives_restart_and_reused_slot_is_never_deleted() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    install(&runtime, provider, "same@example.com", "old-access")
        .await
        .unwrap();
    let slot = credentials::token_ref_for(provider.kind(), "same@example.com").unwrap();
    creds
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    runtime.disconnect(provider).await.unwrap();
    assert_eq!(
        runtime.cleanup_refs(provider).await.unwrap(),
        vec![slot.slot()]
    );
    assert_eq!(
        provider_status(&runtime.db, creds.as_ref(), provider)
            .await
            .unwrap()
            .cleanup_pending,
        1
    );
    let restarted = CalendarRuntime::new(
        runtime.db.clone(),
        creds.clone(),
        NetworkPolicy::new().unwrap(),
    );
    restarted.process_cleanup(provider).await.unwrap(); // start-of-connect retry still fails
    assert_eq!(
        restarted.cleanup_refs(provider).await.unwrap(),
        vec![slot.slot()]
    );
    install(&restarted, provider, "same@example.com", "new-access")
        .await
        .unwrap();
    assert!(restarted.cleanup_refs(provider).await.unwrap().is_empty());
    let new = creds.get(&slot).unwrap();
    creds
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..3 {
        restarted.process_cleanup(provider).await.unwrap();
    }
    assert_eq!(creds.get(&slot).unwrap().expose(), new.expose());
    // A stale list from an earlier interrupted cleanup must also preserve a live row.
    settings::set(runtime.db.pool(), cleanup_key(provider), &vec![slot.slot()])
        .await
        .unwrap();
    restarted.process_cleanup(provider).await.unwrap();
    assert!(restarted.cleanup_refs(provider).await.unwrap().is_empty());
    assert_eq!(creds.get(&slot).unwrap().expose(), new.expose());
    creds
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    install(&restarted, provider, "other@example.com", "other-access")
        .await
        .unwrap();
    assert_eq!(
        restarted.cleanup_refs(provider).await.unwrap(),
        vec![slot.slot()]
    );
    let restarted = CalendarRuntime::new(
        runtime.db.clone(),
        creds.clone(),
        NetworkPolicy::new().unwrap(),
    );
    creds
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    restarted.process_cleanup(provider).await.unwrap();
    assert!(restarted.cleanup_refs(provider).await.unwrap().is_empty());
    assert!(!creds.contains(&slot));
}

#[tokio::test]
async fn calendar_imported_and_native_leftovers_are_listed_and_removed_independently() {
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        let (runtime, creds) = lifecycle_runtime().await;
        let positional = format!("calendar-{}-0", provider.wire_str());
        seed_import(&runtime, provider, "import@example.com", &positional).await;
        let earlier = credentials::token_ref_for(provider.kind(), "earlier@example.com").unwrap();
        seed_import(&runtime, provider, "earlier@example.com", earlier.slot()).await;
        runtime.disconnect(provider).await.unwrap();
        assert_eq!(
            tokens_repo::list(runtime.db.pool(), provider.kind())
                .await
                .unwrap()
                .len(),
            2
        );
        install(&runtime, provider, "active@example.com", "active-access")
            .await
            .unwrap();
        let status = provider_status(&runtime.db, creds.as_ref(), provider)
            .await
            .unwrap();
        assert_eq!(status.leftover.len(), 2);
        assert!(matches!(status.leftover[0].origin, LeftoverOrigin::Earlier));
        assert!(matches!(
            status.leftover[1].origin,
            LeftoverOrigin::Openwhispr
        ));
        let json = serde_json::to_string(&status).unwrap();
        for private in [
            "active-access",
            "refresh-fixture",
            "imported-access",
            earlier.slot(),
            &positional,
        ] {
            assert!(!json.contains(private));
        }
        assert!(runtime
            .remove_leftover(provider, "active@example.com")
            .await
            .unwrap_err()
            .contains("Disconnect"));
        runtime
            .remove_leftover(provider, "import@example.com")
            .await
            .unwrap();
        runtime
            .remove_leftover(provider, "import@example.com")
            .await
            .unwrap();
        assert!(!creds.contains(&KeyRef::new(&positional).unwrap()));
        assert_eq!(
            events_repo::count_events(runtime.db.pool(), provider.wire_str(), "import@example.com")
                .await
                .unwrap(),
            0
        );
        runtime.disconnect(provider).await.unwrap();
        assert!(creds.contains(&earlier));
        assert!(
            tokens_repo::read(runtime.db.pool(), provider.kind(), "earlier@example.com")
                .await
                .unwrap()
                .is_some()
        );
        assert!(runtime
            .read_previous_account(provider)
            .await
            .unwrap()
            .is_none());
        // An imported positional row can be the connected account as well.
        settings::set(
            runtime.db.pool(),
            account_key(provider),
            &"earlier@example.com",
        )
        .await
        .unwrap();
        runtime.disconnect(provider).await.unwrap();
        seed_import(&runtime, provider, "import@example.com", &positional).await;
        settings::set(
            runtime.db.pool(),
            account_key(provider),
            &"import@example.com",
        )
        .await
        .unwrap();
        runtime.disconnect(provider).await.unwrap();
        assert!(!creds.contains(&KeyRef::new(&positional).unwrap()));
        assert!(tokens_repo::list(runtime.db.pool(), provider.kind())
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn calendar_removing_a_leftover_alias_never_queues_the_active_slot() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    install(&runtime, provider, "active@example.com", "active-access")
        .await
        .unwrap();
    let slot = credentials::token_ref_for(provider.kind(), "active@example.com").unwrap();
    tokens_repo::upsert(
        runtime.db.pool(),
        provider.kind(),
        "alias@example.com",
        slot.slot(),
        now_epoch() + 3600,
        "scope",
    )
    .await
    .unwrap();
    runtime
        .remove_leftover(provider, "alias@example.com")
        .await
        .unwrap();
    assert!(runtime.cleanup_refs(provider).await.unwrap().is_empty());
    assert!(creds.contains(&slot));
}

#[tokio::test]
async fn calendar_reconnect_uses_native_slot_and_clears_cache_and_sync_record() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    seed_import(
        &runtime,
        provider,
        "import@example.com",
        "calendar-google-12",
    )
    .await;
    settings::set(runtime.db.pool(), last_sync_key(provider), &"stale-record")
        .await
        .unwrap();
    for access in ["first-access", "second-access"] {
        install(&runtime, provider, "import@example.com", access)
            .await
            .unwrap();
        let native = credentials::token_ref_for(provider.kind(), "import@example.com").unwrap();
        assert_eq!(
            tokens_repo::read(runtime.db.pool(), provider.kind(), "import@example.com")
                .await
                .unwrap()
                .unwrap()
                .token_ref,
            native.slot()
        );
        assert!(creds.contains(&native));
        assert!(!creds.contains(&KeyRef::new("calendar-google-12").unwrap()));
        assert_eq!(
            tokens_repo::list(runtime.db.pool(), provider.kind())
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            events_repo::count_events(runtime.db.pool(), "google", "import@example.com")
                .await
                .unwrap(),
            0
        );
        assert!(
            settings::get::<serde_json::Value>(runtime.db.pool(), last_sync_key(provider))
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn calendar_failed_new_grant_deletion_is_queued_and_write_failure_keeps_old_grant() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    install(&runtime, provider, "old@example.com", "old-access")
        .await
        .unwrap();
    creds.fail_set_at.store(
        creds.sets.load(std::sync::atomic::Ordering::SeqCst) + 1,
        std::sync::atomic::Ordering::SeqCst,
    );
    assert_eq!(
        install(&runtime, provider, "new@example.com", "new-access")
            .await
            .unwrap_err(),
        CalendarProblem::Storage
    );
    assert_eq!(
        runtime
            .read_previous_account(provider)
            .await
            .unwrap()
            .as_deref(),
        Some("old@example.com")
    );
    sqlx::query("CREATE TRIGGER refuse_account BEFORE INSERT ON settings WHEN NEW.key LIKE 'calendar.%.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
    creds
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        install(&runtime, provider, "new@example.com", "new-access")
            .await
            .unwrap_err(),
        CalendarProblem::Storage
    );
    let slot = credentials::token_ref_for(provider.kind(), "new@example.com").unwrap();
    assert_eq!(
        runtime.cleanup_refs(provider).await.unwrap(),
        vec![slot.slot()]
    );
    creds
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    runtime.process_cleanup(provider).await.unwrap();
    assert!(!creds.contains(&slot));
}

#[tokio::test]
async fn calendar_binding_status_requires_reconnect_without_network() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    install(&runtime, provider, "user@example.com", "access")
        .await
        .unwrap();
    let slot = credentials::token_ref_for(provider.kind(), "user@example.com").unwrap();
    for binding in [None, Some("another-client")] {
        let bundle = serde_json::json!({ "access_token": "private-access", "refresh_token": "private-refresh", "client_id": binding });
        creds.set(&slot, &Secret::new(bundle.to_string())).unwrap();
        assert_eq!(
            provider_status(&runtime.db, creds.as_ref(), provider)
                .await
                .unwrap()
                .account
                .unwrap()
                .token,
            TokenStatus::ReconnectRequired
        );
        assert!(matches!(
            runtime.sync(provider).await.unwrap(),
            SyncOutcome::TokenUnavailable {
                problem: Some(CalendarProblem::ReconnectRequired),
                ..
            }
        ));
    }
}

#[tokio::test]
async fn calendar_purge_marker_failure_rolls_back_the_cache_purge() {
    let (runtime, _) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    seed_snapshot_calendar(&runtime.db, provider, "cached", "user@example.com").await;
    sqlx::query("CREATE TRIGGER refuse_marker BEFORE INSERT ON settings WHEN NEW.key = 'calendar.google.lastSync' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
    assert!(runtime
        .prepare_snapshot(provider, "user@example.com")
        .await
        .is_err());
    assert_eq!(
        events_repo::count_events(runtime.db.pool(), "google", "cached")
            .await
            .unwrap(),
        1
    );
    assert!(
        settings::get::<SyncRecord>(runtime.db.pool(), last_sync_key(provider))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn calendar_missing_restore_bundle_and_disconnect_transaction_failure() {
    let (runtime, creds) = lifecycle_runtime().await;
    let provider = CalendarProvider::Google;
    install(&runtime, provider, "user@example.com", "old-access")
        .await
        .unwrap();
    let slot = credentials::token_ref_for(provider.kind(), "user@example.com").unwrap();
    creds.delete(&slot).unwrap();
    sqlx::query("CREATE TRIGGER refuse_account BEFORE INSERT ON settings WHEN NEW.key = 'calendar.google.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
    assert_eq!(
        install(&runtime, provider, "user@example.com", "new-access")
            .await
            .unwrap_err(),
        CalendarProblem::ReconnectRequired
    );
    assert!(!creds.contains(&slot));
    sqlx::query("DROP TRIGGER refuse_account")
        .execute(runtime.db.pool())
        .await
        .unwrap();
    install(&runtime, provider, "user@example.com", "working-access")
        .await
        .unwrap();
    seed_snapshot_calendar(&runtime.db, provider, "cached", "user@example.com").await;
    sqlx::query("CREATE TRIGGER refuse_disconnect BEFORE DELETE ON settings WHEN OLD.key = 'calendar.google.account' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
    assert!(runtime.disconnect(provider).await.is_err());
    assert!(creds.contains(&slot));
    assert!(
        tokens_repo::read(runtime.db.pool(), provider.kind(), "user@example.com")
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        events_repo::count_events(runtime.db.pool(), "google", "cached")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        runtime
            .read_previous_account(provider)
            .await
            .unwrap()
            .as_deref(),
        Some("user@example.com")
    );
    assert!(runtime.cleanup_refs(provider).await.unwrap().is_empty());
}

#[tokio::test]
async fn calendar_connect_classifies_pre_consent_storage_failures() {
    let (runtime, _) = lifecycle_runtime().await;
    runtime.db.pool().close().await;
    assert!(matches!(
        runtime.connect(CalendarProvider::Google).await.unwrap(),
        ConnectOutcome::Failed {
            problem: CalendarProblem::Storage
        }
    ));
    assert!(matches!(
        runtime.control(CalendarProvider::Google).state().operation,
        CalendarOperation::Idle
    ));
}

#[tokio::test]
async fn calendar_sync_record_write_failure_is_classified() {
    let (runtime, _) = lifecycle_runtime().await;
    sqlx::query("CREATE TRIGGER refuse_marker BEFORE INSERT ON settings WHEN NEW.key = 'calendar.google.lastSync' BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(runtime.db.pool()).await.unwrap();
    let outcome = runtime
        .record_sync(
            CalendarProvider::Google,
            "user@example.com",
            SyncOutcome::Completed {
                events_upserted: 0,
                events_removed: 0,
                calendar_errors: vec![],
            },
        )
        .await;
    assert!(matches!(
        outcome,
        SyncOutcome::Failed {
            problem: Some(CalendarProblem::Storage),
            ..
        }
    ));
}

#[test]
fn calendar_problem_classification_is_allowlisted_and_contextual() {
    use kw_calendar_core::ExchangeError as E;
    use CalendarProblem as P;
    let google = CalendarProvider::Google;
    let microsoft = CalendarProvider::Microsoft;
    for (provider, code, expected) in [
        (google, "access_denied", P::AccessDenied),
        (microsoft, "access_denied", P::AccessDenied),
        (google, "admin_policy_enforced", P::AppBlocked),
        (google, "org_internal", P::AppBlocked),
        (google, "redirect_uri_mismatch", P::ClientMisconfigured),
        (google, "private-unknown-error", P::InvalidResponse),
        (microsoft, "org_internal", P::InvalidResponse),
    ] {
        let error = CalendarError::AuthorizationDenied {
            error: code.into(),
            description: Some("private-description".into()),
        };
        assert_eq!(classify(&error, provider, false), expected);
        assert!(
            !serde_json::to_string(&ConnectOutcome::Failed { problem: expected })
                .unwrap()
                .contains("private")
        );
    }
    for (code, expected) in [
        ("65001", P::AdminConsentRequired),
        ("90094", P::AdminConsentRequired),
        ("90095", P::AdminConsentRequired),
        ("50011", P::ClientMisconfigured),
        ("700016", P::ClientMisconfigured),
        ("650010", P::InvalidResponse),
    ] {
        let description = Some(format!("AADSTS{code}: private-description"));
        for error in [
            CalendarError::AuthorizationDenied {
                error: "unknown".into(),
                description: description.clone(),
            },
            CalendarError::Exchange(E::Rejected {
                error: "unknown".into(),
                description,
            }),
        ] {
            assert_eq!(classify(&error, microsoft, false), expected);
            assert_eq!(classify(&error, google, false), P::InvalidResponse);
        }
    }
    for (code, refresh, expected) in [
        ("invalid_client", false, P::ClientRejected),
        ("unauthorized_client", false, P::ClientRejected),
        ("invalid_grant", false, P::InvalidResponse),
        ("invalid_grant", true, P::ReconnectRequired),
    ] {
        assert_eq!(
            classify(
                &CalendarError::Exchange(E::Rejected {
                    error: code.into(),
                    description: None
                }),
                google,
                refresh
            ),
            expected
        );
    }
    for (error, expected) in [
        (CalendarError::ReconnectRequired, P::ReconnectRequired),
        (CalendarError::StateMismatch, P::InvalidResponse),
        (CalendarError::MissingCallbackParams, P::InvalidResponse),
        (CalendarError::NoRefreshToken, P::InvalidResponse),
        (
            CalendarError::Exchange(E::MalformedResponse),
            P::InvalidResponse,
        ),
        (
            CalendarError::Credential(kw_security::CredentialError::Backend("private".into())),
            P::Storage,
        ),
        (CalendarError::Storage(sqlx::Error::PoolClosed), P::Storage),
    ] {
        assert_eq!(classify(&error, google, false), expected);
    }
    for status in [401, 403, 500, 503] {
        assert_eq!(
            classify_sync(&kw_calendar_core::SyncError::HttpStatus { status }),
            if status >= 500 {
                P::ProviderUnavailable
            } else {
                P::ClientMisconfigured
            }
        );
    }
    for (status, expected) in [
        (400, P::InvalidResponse),
        (499, P::InvalidResponse),
        (500, P::ProviderUnavailable),
        (503, P::ProviderUnavailable),
        (599, P::ProviderUnavailable),
        (600, P::InvalidResponse),
    ] {
        for provider in [google, microsoft] {
            for refresh in [false, true] {
                assert_eq!(
                    classify(
                        &CalendarError::Exchange(E::HttpStatus { status }),
                        provider,
                        refresh
                    ),
                    expected
                );
            }
        }
    }
    assert_eq!(
        classify_redirect(&kw_calendar_core::RedirectError::TimedOut),
        P::TimedOut
    );
    assert_eq!(
        classify_redirect(&kw_calendar_core::RedirectError::Bind(
            std::io::Error::other("fixture")
        )),
        P::Network
    );
    assert_eq!(
        classify_redirect(&kw_calendar_core::RedirectError::MalformedRequest),
        P::InvalidResponse
    );
    // Construct a reqwest error without performing a request.
    #[allow(clippy::disallowed_methods)]
    let transport = reqwest::Client::new()
        .get("invalid-url")
        .build()
        .unwrap_err();
    let problem = classify(&CalendarError::Exchange(E::Http(transport)), google, true);
    assert!(matches!(
        sync_failure(problem),
        SyncOutcome::Failed {
            problem: Some(P::Network),
            ..
        }
    ));
    let old: SyncOutcome =
        serde_json::from_str(r#"{"state":"failed","message":"legacy"}"#).unwrap();
    assert!(matches!(old, SyncOutcome::Failed { problem: None, .. }));
}

async fn write_client_id(
    db: &Db,
    provider: CalendarProvider,
    id: Option<String>,
) -> Result<(), kw_storage::StorageError> {
    if let Some(id) = id {
        settings::set(db.pool(), client_id_key(provider), &id).await
    } else {
        settings::remove(db.pool(), client_id_key(provider)).await
    }
}

fn snapshot_runtime(db: &Db) -> CalendarRuntime {
    CalendarRuntime::new(
        db.clone(),
        Arc::new(kw_security::MemoryCredentialStore::new()),
        NetworkPolicy::new().unwrap(),
    )
}

#[tokio::test]
async fn calendar_failures_and_item_errors_report_partial_success_without_losing_counters() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    for id in ["bad", "good", "unreadable"] {
        seed_snapshot_calendar(&db, CalendarProvider::Google, id, "user@example.com").await;
    }
    let calendars =
        calendars_repo::list_calendars(db.pool(), CalendarProviderKind::Google, "user@example.com")
            .await
            .unwrap();
    let start = events_repo::parse_row_instant("2019-01-01").unwrap();
    let end = events_repo::parse_row_instant("2021-01-01").unwrap();
    let outcome = sync_selected_calendars(calendars, |id| {
        let runtime = &runtime;
        async move {
            if id == "bad" {
                return Err(CalendarProblem::Network);
            }
            let keep_ids = if id == "unreadable" {
                vec![events_repo::row_id("google", &id, "old")]
            } else {
                vec![]
            };
            runtime
                .commit_snapshot(
                    CalendarProvider::Google,
                    &id,
                    &start,
                    &end,
                    kw_calendar_core::sync_support::WindowSnapshot {
                        rows: vec![],
                        keep_ids,
                    },
                )
                .await
        }
    })
    .await;
    let SyncOutcome::Completed {
        events_upserted,
        events_removed,
        calendar_errors,
    } = outcome
    else {
        panic!("expected partial completion");
    };
    assert_eq!((events_upserted, events_removed), (0, 1));
    assert_eq!(
        calendar_errors,
        [
            "bad: Could not reach the calendar provider. Try again.",
            "1 event in unreadable had a time that could not be read"
        ]
    );
    assert_eq!(
        events_repo::count_events(db.pool(), "google", "bad")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        events_repo::count_events(db.pool(), "google", "good")
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        events_repo::count_events(db.pool(), "google", "unreadable")
            .await
            .unwrap(),
        1
    );
}

async fn seed_snapshot_calendar(db: &Db, provider: CalendarProvider, id: &str, email: &str) {
    let table = match provider {
        CalendarProvider::Google => "google_calendars",
        CalendarProvider::Microsoft => "microsoft_calendars",
    };
    sqlx::query(&format!(
        "INSERT INTO {table} (id, summary, account_email) VALUES (?, ?, ?)"
    ))
    .bind(id)
    .bind(id)
    .bind(email)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("INSERT INTO calendar_events (id, provider, calendar_id, start_time, end_time) VALUES (?, ?, ?, '2020-01-01', '2020-01-02')")
        .bind(events_repo::row_id(provider.wire_str(), id, "old")).bind(provider.wire_str()).bind(id).execute(db.pool()).await.unwrap();
}

#[test]
fn old_sync_records_default_to_an_ungated_snapshot() {
    let record: SyncRecord = serde_json::from_str(
        r#"{"at":"2026-01-01T00:00:00Z","outcome":{"state":"failed","message":"old"}}"#,
    )
    .unwrap();
    assert_eq!(record.snapshot_version, 0);
    assert!(record.account.is_none());
    assert!(record.last_success_at.is_none());
}

#[tokio::test]
async fn snapshot_gate_purges_only_this_accounts_provider_before_any_new_rows() {
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        for mode in ["missing", "version-zero", "other-account"] {
            let db = Db::open_in_memory().await.unwrap();
            let runtime = snapshot_runtime(&db);
            seed_snapshot_calendar(&db, provider, "current", "user@example.com").await;
            seed_snapshot_calendar(&db, provider, "other", "other@example.com").await;
            let other_provider = match provider {
                CalendarProvider::Google => CalendarProvider::Microsoft,
                CalendarProvider::Microsoft => CalendarProvider::Google,
            };
            seed_snapshot_calendar(&db, other_provider, "current", "user@example.com").await;
            if mode != "missing" {
                let record = SyncRecord {
                    at: "2026-01-01T00:00:00Z".to_owned(),
                    outcome: SyncOutcome::Failed {
                        problem: Some(CalendarProblem::Storage),
                        message: "previous".to_owned(),
                    },
                    account: Some(
                        if mode == "other-account" {
                            "other@example.com"
                        } else {
                            "user@example.com"
                        }
                        .to_owned(),
                    ),
                    snapshot_version: if mode == "other-account" { 1 } else { 0 },
                    last_success_at: Some("2025-12-01T00:00:00Z".to_owned()),
                };
                settings::set(db.pool(), last_sync_key(provider), &record)
                    .await
                    .unwrap();
            }
            runtime
                .prepare_snapshot(provider, "user@example.com")
                .await
                .unwrap();
            assert_eq!(
                events_repo::count_events(db.pool(), provider.wire_str(), "current")
                    .await
                    .unwrap(),
                0
            );
            assert_eq!(
                events_repo::count_events(db.pool(), provider.wire_str(), "other")
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(
                events_repo::count_events(db.pool(), other_provider.wire_str(), "current")
                    .await
                    .unwrap(),
                1
            );
            let gate = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(gate.snapshot_version, 1);
            assert_eq!(gate.account.as_deref(), Some("user@example.com"));
            if mode != "version-zero" {
                assert_ne!(gate.at, "2026-01-01T00:00:00Z");
                assert!(gate.last_success_at.is_none());
                assert!(
                    matches!(gate.outcome, SyncOutcome::Failed { message, problem: None } if message == "The first sync after an update did not finish.")
                );
            } else {
                assert_eq!(gate.at, "2026-01-01T00:00:00Z");
                assert_eq!(
                    gate.last_success_at.as_deref(),
                    Some("2025-12-01T00:00:00Z")
                );
                assert!(
                    matches!(gate.outcome, SyncOutcome::Failed { message, problem: Some(CalendarProblem::Storage) } if message == "previous")
                );
            }
            // Version one for this account is idempotent, even with new
            // rows outside the snapshot window left by a later sync.
            sqlx::query("INSERT INTO calendar_events (id, provider, calendar_id, start_time, end_time) VALUES ('new', ?, 'current', '2030-01-01', '2030-01-02')")
                .bind(provider.wire_str()).execute(db.pool()).await.unwrap();
            runtime
                .prepare_snapshot(provider, "user@example.com")
                .await
                .unwrap();
            assert_eq!(
                events_repo::count_events(db.pool(), provider.wire_str(), "current")
                    .await
                    .unwrap(),
                1
            );
        }
    }
}

#[tokio::test]
async fn undecodable_sync_record_is_replaced_by_snapshot_gate_and_sync_result() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    let provider = CalendarProvider::Google;
    let key = last_sync_key(provider);
    seed_snapshot_calendar(&db, provider, "current", "user@example.com").await;
    settings::set(db.pool(), key, &"undecodable sync record")
        .await
        .unwrap();
    assert!(matches!(
        settings::get::<SyncRecord>(db.pool(), key).await,
        Ok(None)
    ));

    runtime
        .prepare_snapshot(provider, "user@example.com")
        .await
        .unwrap();
    assert_eq!(
        events_repo::count_events(db.pool(), "google", "current")
            .await
            .unwrap(),
        0
    );
    let gate = settings::get::<SyncRecord>(db.pool(), key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gate.account.as_deref(), Some("user@example.com"));
    assert_eq!(gate.snapshot_version, 1);
    assert!(gate.last_success_at.is_none());
    assert!(
        matches!(gate.outcome, SyncOutcome::Failed { message, problem: None } if message == "The first sync after an update did not finish.")
    );

    // A normal result preserves the repaired gate. Also exercise recording
    // directly over corrupt history, as a token failure can precede gating.
    for corrupt_again in [false, true] {
        if corrupt_again {
            settings::set(db.pool(), key, &42).await.unwrap();
            assert!(matches!(
                settings::get::<SyncRecord>(db.pool(), key).await,
                Ok(None)
            ));
        }
        runtime
            .record_sync(
                provider,
                "user@example.com",
                SyncOutcome::TokenUnavailable {
                    problem: Some(CalendarProblem::ReconnectRequired),
                    message: "unavailable".to_owned(),
                },
            )
            .await;
        let record = settings::get::<SyncRecord>(db.pool(), key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.account.as_deref(), Some("user@example.com"));
        assert_eq!(record.snapshot_version, if corrupt_again { 0 } else { 1 });
        assert!(record.last_success_at.is_none());
        assert!(
            matches!(record.outcome, SyncOutcome::TokenUnavailable { message, .. } if message == "unavailable")
        );
    }
}

#[tokio::test]
async fn last_success_changes_only_after_full_success_and_token_failure_cannot_skip_gate() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    let provider = CalendarProvider::Google;
    let old = SyncRecord {
        at: "2026-01-01T00:00:00Z".to_owned(),
        outcome: SyncOutcome::Failed {
            problem: Some(CalendarProblem::Storage),
            message: "previous".to_owned(),
        },
        account: Some("other@example.com".to_owned()),
        snapshot_version: 1,
        last_success_at: Some("2025-12-01T00:00:00Z".to_owned()),
    };
    settings::set(db.pool(), last_sync_key(provider), &old)
        .await
        .unwrap();
    runtime
        .record_sync(
            provider,
            "user@example.com",
            SyncOutcome::TokenUnavailable {
                problem: Some(CalendarProblem::ReconnectRequired),
                message: "unavailable".to_owned(),
            },
        )
        .await;
    let token_failure = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(token_failure.snapshot_version, 0);
    assert!(token_failure.last_success_at.is_none());
    runtime
        .prepare_snapshot(provider, "user@example.com")
        .await
        .unwrap();
    for outcome in [
        SyncOutcome::Failed {
            problem: Some(CalendarProblem::Storage),
            message: "failed".to_owned(),
        },
        SyncOutcome::TokenUnavailable {
            problem: Some(CalendarProblem::ReconnectRequired),
            message: "unavailable".to_owned(),
        },
        SyncOutcome::Completed {
            events_upserted: 1,
            events_removed: 0,
            calendar_errors: vec!["partial".to_owned()],
        },
    ] {
        runtime
            .record_sync(provider, "user@example.com", outcome)
            .await;
        let record = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
            .await
            .unwrap()
            .unwrap();
        assert!(record.last_success_at.is_none());
        assert_eq!(record.snapshot_version, 1);
    }
    runtime
        .record_sync(
            provider,
            "user@example.com",
            SyncOutcome::Completed {
                events_upserted: 0,
                events_removed: 0,
                calendar_errors: vec![],
            },
        )
        .await;
    let record = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.last_success_at.as_deref(), Some(record.at.as_str()));
    assert_ne!(record.last_success_at, old.last_success_at);
    assert_eq!(record.account.as_deref(), Some("user@example.com"));
    assert_eq!(record.snapshot_version, 1);
    runtime
        .record_sync(
            provider,
            "user@example.com",
            SyncOutcome::Completed {
                events_upserted: 1,
                events_removed: 0,
                calendar_errors: vec!["partial".to_owned()],
            },
        )
        .await;
    let partial = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(partial.last_success_at, record.last_success_at);
}

#[tokio::test]
async fn unreadable_item_preserves_its_row_and_counts_as_a_calendar_error() {
    let db = Db::open_in_memory().await.unwrap();
    let runtime = snapshot_runtime(&db);
    seed_snapshot_calendar(&db, CalendarProvider::Google, "team", "user@example.com").await;
    let id = events_repo::row_id("google", "team", "old");
    sqlx::query("UPDATE calendar_events SET start_time = '2026-11-11T09:00:00Z', end_time = '2026-11-11T10:00:00Z' WHERE id = ?")
        .bind(&id).execute(db.pool()).await.unwrap();
    let start = events_repo::parse_row_instant("2026-11-10").unwrap();
    let end = start + chrono::Duration::days(31);
    let (upserted, removed, unreadable) = runtime
        .commit_snapshot(
            CalendarProvider::Google,
            "team",
            &start,
            &end,
            kw_calendar_core::sync_support::WindowSnapshot {
                rows: vec![],
                keep_ids: vec![id],
            },
        )
        .await
        .unwrap();
    assert_eq!((upserted, removed, unreadable), (0, 0, 1));
    assert_eq!(
        events_repo::count_events(db.pool(), "google", "team")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        time_error("Team calendar", unreadable),
        "1 event in Team calendar had a time that could not be read"
    );
}

#[test]
fn every_provider_has_distinct_settings_keys() {
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        assert!(kw_storage::settings::check_key(client_id_key(provider)).is_ok());
        assert!(kw_storage::settings::check_key(account_key(provider)).is_ok());
        assert!(kw_storage::settings::check_key(last_sync_key(provider)).is_ok());
    }
    assert_ne!(
        client_id_key(CalendarProvider::Google),
        client_id_key(CalendarProvider::Microsoft)
    );
    assert_ne!(
        account_key(CalendarProvider::Google),
        account_key(CalendarProvider::Microsoft)
    );
}

#[test]
fn the_wire_provider_maps_onto_the_calendar_core_kind() {
    assert_eq!(
        CalendarProvider::Google.kind(),
        CalendarProviderKind::Google
    );
    assert_eq!(
        CalendarProvider::Microsoft.kind(),
        CalendarProviderKind::Microsoft
    );
}

#[test]
#[cfg(not(target_os = "linux"))]
fn the_browser_command_carries_the_url_verbatim_as_one_argument() {
    // Whichever platform this was built for, the url must appear intact
    // as its own argument -- never folded into a single string that a
    // shell would have to re-split, which is exactly the injection this
    // exists to avoid. See the module doc on why `rundll32` rather than
    // `cmd /c start` on Windows.
    let url = "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&scope=x&state=y";
    let (_program, args) = browser_command(url);
    assert!(args.contains(&url.to_owned()));
}

#[test]
fn connect_outcomes_serialize_with_a_discriminant() {
    let json = serde_json::to_value(ConnectOutcome::Connected {
        account_email: "user@example.com".to_owned(),
        calendars: 3,
    })
    .unwrap();
    assert_eq!(json["state"], "connected");
    assert_eq!(json["accountEmail"], "user@example.com");

    let json = serde_json::to_value(ConnectOutcome::Denied {
        reason: "access_denied".to_owned(),
    })
    .unwrap();
    assert_eq!(json["state"], "denied");
}

#[test]
fn sync_outcomes_serialize_with_a_discriminant() {
    let json = serde_json::to_value(SyncOutcome::Completed {
        events_upserted: 5,
        events_removed: 1,
        calendar_errors: Vec::new(),
    })
    .unwrap();
    assert_eq!(json["state"], "completed");
    assert_eq!(json["eventsUpserted"], 5);

    let json = serde_json::to_value(SyncOutcome::TokenUnavailable {
        problem: Some(CalendarProblem::ReconnectRequired),
        message: "expired".to_owned(),
    })
    .unwrap();
    assert_eq!(json["state"], "token-unavailable");
}

#[tokio::test]
async fn a_never_connected_account_reports_a_missing_token_without_a_database_row() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    let status = token_status(
        &db,
        &creds,
        CalendarProviderKind::Google,
        "nobody@example.com",
    )
    .await
    .unwrap();
    assert_eq!(status, TokenStatus::Missing);
}

#[tokio::test]
async fn a_database_row_with_no_matching_credential_reports_missing_not_active() {
    // An older build or external credential reset can leave metadata
    // behind after its credential is gone. A caller that only looked at the row's `expires_at` would
    // report this account as still connected.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    kw_calendar_core::tokens_repo::upsert(
        db.pool(),
        CalendarProviderKind::Google,
        "user@example.com",
        "calendar-google-abc123",
        now_epoch() + 3_600,
        "calendar.readonly",
    )
    .await
    .unwrap();

    let status = token_status(
        &db,
        &creds,
        CalendarProviderKind::Google,
        "user@example.com",
    )
    .await
    .unwrap();
    assert_eq!(status, TokenStatus::Missing);
}

#[tokio::test]
async fn a_present_credential_within_its_expiry_reports_active() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    write_client_id(&db, CalendarProvider::Google, Some("client".into()))
        .await
        .unwrap();
    let slot =
        credentials::token_ref_for(CalendarProviderKind::Google, "user@example.com").unwrap();
    creds
        .set(
            &slot,
            &credentials::grant_secret(&grant_tokens("access"), "client").unwrap(),
        )
        .unwrap();
    kw_calendar_core::tokens_repo::upsert(
        db.pool(),
        CalendarProviderKind::Google,
        "user@example.com",
        slot.slot(),
        now_epoch() + 3_600,
        "calendar.readonly",
    )
    .await
    .unwrap();

    let status = token_status(
        &db,
        &creds,
        CalendarProviderKind::Google,
        "user@example.com",
    )
    .await
    .unwrap();
    assert_eq!(status, TokenStatus::Active);
}

#[tokio::test]
async fn a_present_credential_past_its_expiry_reports_needs_refresh() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    write_client_id(&db, CalendarProvider::Google, Some("client".into()))
        .await
        .unwrap();
    let slot =
        credentials::token_ref_for(CalendarProviderKind::Google, "user@example.com").unwrap();
    creds
        .set(
            &slot,
            &credentials::grant_secret(&grant_tokens("access"), "client").unwrap(),
        )
        .unwrap();
    kw_calendar_core::tokens_repo::upsert(
        db.pool(),
        CalendarProviderKind::Google,
        "user@example.com",
        slot.slot(),
        now_epoch() - 10,
        "calendar.readonly",
    )
    .await
    .unwrap();

    let status = token_status(
        &db,
        &creds,
        CalendarProviderKind::Google,
        "user@example.com",
    )
    .await
    .unwrap();
    assert_eq!(status, TokenStatus::NeedsRefresh);
}

fn token_unavailable_record(message: &str) -> SyncRecord {
    SyncRecord {
        account: None,
        snapshot_version: 0,
        last_success_at: None,
        at: "2026-01-01T00:00:00Z".to_owned(),
        outcome: SyncOutcome::TokenUnavailable {
            problem: Some(CalendarProblem::ReconnectRequired),
            message: message.to_owned(),
        },
    }
}

#[test]
fn needs_refresh_with_a_recorded_token_failure_becomes_refresh_failed() {
    let record = token_unavailable_record("invalid_grant");
    let combined = combine_token_status(TokenStatus::NeedsRefresh, Some(&record));
    assert_eq!(
        combined,
        TokenStatus::RefreshFailed {
            message: "invalid_grant".to_owned()
        }
    );
}

#[test]
fn needs_refresh_with_no_recorded_sync_stays_needs_refresh() {
    // Expired, but nothing has tried and failed yet -- a real difference
    // from the case above, and the label for it must not say the same
    // thing as a known failure.
    assert_eq!(
        combine_token_status(TokenStatus::NeedsRefresh, None),
        TokenStatus::NeedsRefresh
    );
}

#[test]
fn needs_refresh_with_an_unrelated_recorded_outcome_stays_needs_refresh() {
    let completed = SyncRecord {
        account: None,
        snapshot_version: 0,
        last_success_at: None,
        at: "2026-01-01T00:00:00Z".to_owned(),
        outcome: SyncOutcome::Completed {
            events_upserted: 3,
            events_removed: 0,
            calendar_errors: Vec::new(),
        },
    };
    assert_eq!(
        combine_token_status(TokenStatus::NeedsRefresh, Some(&completed)),
        TokenStatus::NeedsRefresh
    );

    let failed = SyncRecord {
        account: None,
        snapshot_version: 0,
        last_success_at: None,
        at: "2026-01-01T00:00:00Z".to_owned(),
        outcome: SyncOutcome::Failed {
            problem: Some(CalendarProblem::Storage),
            message: "the calendar list could not be read".to_owned(),
        },
    };
    assert_eq!(
        combine_token_status(TokenStatus::NeedsRefresh, Some(&failed)),
        TokenStatus::NeedsRefresh
    );
}

#[test]
fn active_and_missing_are_never_downgraded_by_a_recorded_failure() {
    // `Active` cannot coexist with a *current* recorded `TokenUnavailable`
    // in practice -- see the doc comment -- but this pins that the
    // function does not even try to second-guess either state: only
    // `NeedsRefresh` is ever folded together with the sync record.
    let record = token_unavailable_record("invalid_grant");
    assert_eq!(
        combine_token_status(TokenStatus::Active, Some(&record)),
        TokenStatus::Active
    );
    assert_eq!(
        combine_token_status(TokenStatus::Missing, Some(&record)),
        TokenStatus::Missing
    );
}

#[tokio::test]
async fn a_previous_account_read_failure_is_propagated_not_treated_as_absent() {
    // The regression this guards against: `connect` used to fold a
    // settings-read error into `unwrap_or(None)`, which took the
    // "nothing was previously connected" branch on a database failure
    // and silently skipped disconnecting a different account -- leaving
    // its refresh token live in the OS credential store with nothing
    // pointing at it once `account_key` was overwritten.
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let creds: Arc<dyn CredentialStore> = Arc::new(kw_security::MemoryCredentialStore::new());
    let policy = NetworkPolicy::new().unwrap();
    let runtime = CalendarRuntime::new(db.clone(), creds, policy);

    // A closed pool fails every subsequent query, which is the cheapest
    // way to force `settings::get` into `Err` without a real outage.
    db.pool().close().await;

    let err = runtime
        .read_previous_account(CalendarProvider::Google)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        kw_storage::StorageError::Sqlx(sqlx::Error::PoolClosed)
    ));
    // A caller must be able to distinguish the failure without inspecting prose.
    assert_eq!(storage_problem()(err), CalendarProblem::Storage);
}

#[tokio::test]
async fn calendar_custom_client_updates_and_clears_the_pair() {
    let db = Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    let provider = CalendarProvider::Google;
    let slot = custom_secret_slot().unwrap();
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some(" first "),
        SecretChange::Set {
            value: "first-secret".into(),
        },
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    assert_eq!(
        settings::get::<String>(db.pool(), client_id_key(provider))
            .await
            .unwrap()
            .as_deref(),
        Some("first")
    );
    assert_eq!(creds.get(&slot).unwrap().expose(), "first-secret");
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some("first"),
        SecretChange::Keep,
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    assert_eq!(creds.get(&slot).unwrap().expose(), "first-secret");
    let status =
        serde_json::to_string(&provider_status(&db, &creds, provider).await.unwrap()).unwrap();
    assert!(!status.contains("first-secret"));
    assert!(status.contains("\"customGoogleSecretConfigured\":true"));
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some("second"),
        SecretChange::Keep,
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    assert!(!creds.contains(&slot));
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some("third"),
        SecretChange::Set {
            value: "third-secret".into(),
        },
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    assert_eq!(creds.get(&slot).unwrap().expose(), "third-secret");
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some("third"),
        SecretChange::Clear,
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    assert!(!creds.contains(&slot));
    for cleared in [None, Some(" ")] {
        persist_custom_client(
            &db,
            &creds,
            provider,
            Some("third"),
            SecretChange::Set {
                value: "third-secret".into(),
            },
            |id| write_client_id(&db, provider, id),
        )
        .await
        .unwrap();
        persist_custom_client(&db, &creds, provider, cleared, SecretChange::Keep, |id| {
            write_client_id(&db, provider, id)
        })
        .await
        .unwrap();
        assert!(!creds.contains(&slot));
        assert!(settings::get::<String>(db.pool(), client_id_key(provider))
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn calendar_custom_client_rejects_invalid_secret_edits() {
    let db = Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    for change in [
        SecretChange::Clear,
        SecretChange::Set {
            value: "private-value".into(),
        },
    ] {
        let error = persist_custom_client(
            &db,
            &creds,
            CalendarProvider::Microsoft,
            Some("id"),
            change,
            |id| write_client_id(&db, CalendarProvider::Microsoft, id),
        )
        .await
        .unwrap_err();
        assert!(!error.contains("private-value"));
    }
    for id in [None, Some(" ")] {
        assert!(persist_custom_client(
            &db,
            &creds,
            CalendarProvider::Google,
            id,
            SecretChange::Set {
                value: "private-value".into()
            },
            |id| write_client_id(&db, CalendarProvider::Google, id)
        )
        .await
        .is_err());
    }
    assert!(settings::keys(db.pool()).await.unwrap().is_empty());
    assert!(!creds.contains(&custom_secret_slot().unwrap()));
    assert!(!format!(
        "{:?}",
        SecretChange::Set {
            value: "private-value".into()
        }
    )
    .contains("private-value"));
}

#[tokio::test]
async fn calendar_custom_client_settings_failure_restores_the_previous_pair() {
    let db = Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    let provider = CalendarProvider::Google;
    let slot = custom_secret_slot().unwrap();
    // Fail only writes, so reads and credential changes succeed first.
    sqlx::query("CREATE TRIGGER reject_calendar_insert BEFORE INSERT ON settings BEGIN SELECT RAISE(FAIL, 'injected failure'); END").execute(db.pool()).await.unwrap();
    assert!(persist_custom_client(
        &db,
        &creds,
        provider,
        Some("new"),
        SecretChange::Set {
            value: "new-secret".into()
        },
        |id| write_client_id(&db, provider, id)
    )
    .await
    .is_err());
    assert!(!creds.contains(&slot));
    sqlx::query("DROP TRIGGER reject_calendar_insert")
        .execute(db.pool())
        .await
        .unwrap();
    persist_custom_client(
        &db,
        &creds,
        provider,
        Some("old"),
        SecretChange::Set {
            value: "old-secret".into(),
        },
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER reject_calendar_insert BEFORE INSERT ON settings BEGIN SELECT RAISE(FAIL, 'injected failure'); END").execute(db.pool()).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_calendar_delete BEFORE DELETE ON settings BEGIN SELECT RAISE(FAIL, 'injected failure'); END").execute(db.pool()).await.unwrap();
    for (id, change) in [
        (
            Some("new"),
            SecretChange::Set {
                value: "new-secret".into(),
            },
        ),
        (Some("new"), SecretChange::Keep),
        (None, SecretChange::Keep),
    ] {
        assert!(
            persist_custom_client(&db, &creds, provider, id, change, |id| write_client_id(
                &db, provider, id
            ))
            .await
            .is_err()
        );
        assert_eq!(creds.get(&slot).unwrap().expose(), "old-secret");
        assert_eq!(
            settings::get::<String>(db.pool(), client_id_key(provider))
                .await
                .unwrap()
                .as_deref(),
            Some("old")
        );
    }
}

#[tokio::test]
async fn calendar_custom_client_injected_write_failure_restores_the_previous_pair() {
    let db = Db::open_in_memory().await.unwrap();
    let creds = kw_security::MemoryCredentialStore::new();
    let provider = CalendarProvider::Google;
    let slot = custom_secret_slot().unwrap();
    for previous_id in [None, Some("old")] {
        persist_custom_client(
            &db,
            &creds,
            provider,
            previous_id,
            if previous_id.is_some() {
                SecretChange::Set {
                    value: "old-secret".into(),
                }
            } else {
                SecretChange::Keep
            },
            |id| write_client_id(&db, provider, id),
        )
        .await
        .unwrap();
        for (id, change) in [
            (
                Some("new"),
                SecretChange::Set {
                    value: "new-secret".into(),
                },
            ),
            (Some("new"), SecretChange::Keep),
            (None, SecretChange::Keep),
        ] {
            let secret_set = matches!(&change, SecretChange::Set { .. });
            let error = persist_custom_client(&db, &creds, provider, id, change, |normalized_id| {
                assert_eq!(normalized_id.as_deref(), id);
                // The write callback runs after the credential edit.
                assert_eq!(creds.contains(&slot), secret_set);
                std::future::ready(Err(kw_storage::StorageError::Sqlx(sqlx::Error::PoolClosed)))
            })
            .await
            .unwrap_err();
            assert!(error.contains("could not save the client ID"));
            assert_eq!(
                settings::get::<String>(db.pool(), client_id_key(provider))
                    .await
                    .unwrap()
                    .as_deref(),
                previous_id
            );
            assert_eq!(creds.contains(&slot), previous_id.is_some());
            if previous_id.is_some() {
                assert_eq!(creds.get(&slot).unwrap().expose(), "old-secret");
            }
        }
    }
}

#[cfg(feature = "tauri-test")]
#[tokio::test]
async fn calendar_custom_client_refuses_an_existing_operation_guard() {
    use tauri::Manager as _;

    let db = Db::open_in_memory().await.unwrap();
    let runtime = Arc::new(CalendarRuntime::new(
        db.clone(),
        Arc::new(kw_security::MemoryCredentialStore::new()),
        NetworkPolicy::new().unwrap(),
    ));
    let app = tauri::test::mock_builder()
        .manage(runtime.clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let _guard = runtime
        .control(CalendarProvider::Google)
        .guard
        .try_lock()
        .unwrap();
    let expected = "a calendar connection or sync is already in progress";
    assert_eq!(
        calendar_set_custom_client(
            app.state(),
            CalendarProvider::Google,
            Some("id".into()),
            SecretChange::Keep,
        )
        .await
        .unwrap_err(),
        expected,
    );
    assert_eq!(
        calendar_set_client_id(app.state(), CalendarProvider::Google, "id".into())
            .await
            .unwrap_err(),
        expected,
    );
    assert!(settings::keys(db.pool()).await.unwrap().is_empty());
}
#[cfg(feature = "tauri-test")]
#[tokio::test]
async fn calendar_notifier_counts_client_selection_and_cleanup_commands() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tauri::Manager as _;

    let db = Db::open_in_memory().await.unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let runtime = Arc::new(snapshot_runtime(&db).with_notifier(Arc::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    })));
    let app = tauri::test::mock_builder()
        .manage(runtime.clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let provider = CalendarProvider::Google;
    calendar_set_client_id(app.state(), provider, "custom".into())
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    calendar_set_custom_client(app.state(), provider, None, SecretChange::Keep)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
    seed_snapshot_calendar(&db, provider, "primary", "reader@example.com").await;
    calendar_set_selected(app.state(), provider, "primary".into(), false)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 3);
    calendar_retry_cleanup(app.state(), provider).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 4);
    // Each rejected command also completes once, even before acquiring a
    // guard. The ongoing operation retains sole ownership of its state.
    let _guard = runtime
        .control(provider)
        .acquire(CalendarOperation::Connecting)
        .unwrap();
    assert!(
        calendar_set_client_id(app.state(), provider, "other".into())
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 5);
    assert!(
        calendar_set_custom_client(app.state(), provider, None, SecretChange::Keep)
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 6);
    assert!(
        calendar_set_selected(app.state(), provider, "primary".into(), true)
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 7);
    assert!(calendar_retry_cleanup(app.state(), provider).await.is_err());
    assert_eq!(count.load(Ordering::SeqCst), 8);
}

#[derive(Debug)]
struct RefusingCredentialWrites(kw_security::MemoryCredentialStore);

impl CredentialStore for RefusingCredentialWrites {
    fn get(&self, key: &KeyRef) -> Result<Secret, kw_security::CredentialError> {
        self.0.get(key)
    }
    fn set(&self, _key: &KeyRef, _secret: &Secret) -> Result<(), kw_security::CredentialError> {
        Err(kw_security::CredentialError::Backend(
            "private-backend-detail".into(),
        ))
    }
    fn delete(&self, _key: &KeyRef) -> Result<(), kw_security::CredentialError> {
        Err(kw_security::CredentialError::Backend(
            "private-backend-detail".into(),
        ))
    }
}

#[derive(Debug)]
struct PresenceOnlyCredentials(bool);

impl CredentialStore for PresenceOnlyCredentials {
    fn get(&self, _key: &KeyRef) -> Result<Secret, kw_security::CredentialError> {
        panic!("status must not read the custom secret value");
    }
    fn set(&self, _key: &KeyRef, _secret: &Secret) -> Result<(), kw_security::CredentialError> {
        panic!("status must not write credentials");
    }
    fn delete(&self, _key: &KeyRef) -> Result<(), kw_security::CredentialError> {
        panic!("status must not delete credentials");
    }
    fn contains(&self, key: &KeyRef) -> bool {
        assert_eq!(key, &custom_secret_slot().unwrap());
        self.0
    }
}

#[tokio::test]
async fn calendar_status_checks_custom_secret_presence_without_reading_it() {
    let db = Db::open_in_memory().await.unwrap();
    for present in [false, true] {
        let credentials = PresenceOnlyCredentials(present);
        for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
            let status = provider_status(&db, &credentials, provider).await.unwrap();
            assert_eq!(
                status.custom_google_secret_configured,
                present && provider == CalendarProvider::Google
            );
        }
    }
}

#[tokio::test]
async fn calendar_credential_write_failure_keeps_the_previous_pair() {
    let db = Db::open_in_memory().await.unwrap();
    let memory = kw_security::MemoryCredentialStore::new();
    let provider = CalendarProvider::Google;
    persist_custom_client(
        &db,
        &memory,
        provider,
        Some("old"),
        SecretChange::Set {
            value: "old-secret".into(),
        },
        |id| write_client_id(&db, provider, id),
    )
    .await
    .unwrap();
    let creds = RefusingCredentialWrites(memory);
    for change in [
        SecretChange::Keep,
        SecretChange::Set {
            value: "new-secret".into(),
        },
        SecretChange::Clear,
    ] {
        let error = persist_custom_client(&db, &creds, provider, Some("new"), change, |id| {
            write_client_id(&db, provider, id)
        })
        .await
        .unwrap_err();
        assert!(!error.contains("private-backend-detail"));
        assert!(!error.contains("new-secret"));
        assert_eq!(
            creds.get(&custom_secret_slot().unwrap()).unwrap().expose(),
            "old-secret"
        );
        assert_eq!(
            settings::get::<String>(db.pool(), client_id_key(provider))
                .await
                .unwrap()
                .as_deref(),
            Some("old")
        );
    }
}

#[tokio::test]
async fn calendar_runtime_resolves_custom_clients_without_exposing_secrets() {
    let db = Db::open_in_memory().await.unwrap();
    let credentials = Arc::new(kw_security::MemoryCredentialStore::new());
    let runtime = CalendarRuntime::new(
        db.clone(),
        credentials.clone(),
        NetworkPolicy::new().unwrap(),
    );
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        persist_custom_client(
            &db,
            credentials.as_ref(),
            provider,
            Some("custom-id"),
            SecretChange::Keep,
            |id| write_client_id(&db, provider, id),
        )
        .await
        .unwrap();
        let client = runtime.client(provider).await.unwrap();
        assert_eq!(client.client_id(), "custom-id");
        assert_eq!(client.kind(), provider.kind());
        assert!(client.client_secret().is_none());
        let status = provider_status(&db, credentials.as_ref(), provider)
            .await
            .unwrap();
        assert_eq!(status.client_source, ClientSource::Custom);
        assert!(status.client_id_configured);
        assert_eq!(status.custom_client_id.as_deref(), Some("custom-id"));
        assert!(!status.custom_google_secret_configured);
    }
    persist_custom_client(
        &db,
        credentials.as_ref(),
        CalendarProvider::Google,
        Some("custom-id"),
        SecretChange::Set {
            value: "custom-secret".into(),
        },
        |id| write_client_id(&db, CalendarProvider::Google, id),
    )
    .await
    .unwrap();
    let client = runtime.client(CalendarProvider::Google).await.unwrap();
    assert_eq!(client.client_secret().unwrap().expose(), "custom-secret");
    for provider in [CalendarProvider::Google, CalendarProvider::Microsoft] {
        let status = provider_status(&db, credentials.as_ref(), provider)
            .await
            .unwrap();
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("custom-secret"));
        assert_eq!(
            status.custom_google_secret_configured,
            provider == CalendarProvider::Google
        );
    }
}
