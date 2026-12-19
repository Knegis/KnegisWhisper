//! Refresh a connected account and publish complete per-calendar snapshots.

use super::*;

impl CalendarRuntime {
    /// Refresh the calendar list and every selected calendar's events for
    /// whichever account is connected for `provider`.
    pub async fn sync(&self, provider: CalendarProvider) -> CmdResult<SyncOutcome> {
        let _notify = self.notify_on_completion();
        let guard = self.control(provider).acquire(CalendarOperation::Syncing)?;
        self.sync_guarded(provider, guard).await
    }

    /// Both entry points hold the same non-waiting guard. Record the monotonic
    /// attempt before any fallible work, including cleanup or token lookup.
    pub(super) async fn sync_guarded(
        &self,
        provider: CalendarProvider,
        _guard: OperationGuard<'_>,
    ) -> CmdResult<SyncOutcome> {
        *self.control(provider).attempt_clock() = Some(Instant::now());
        if let Err(problem) = self.process_cleanup(provider).await {
            return Ok(sync_failure(problem));
        }
        let email = match self.read_previous_account(provider).await {
            Ok(Some(email)) => email,
            Ok(None) => return Err(format!("no {} account is connected", provider.name())),
            Err(_) => return Ok(sync_failure(CalendarProblem::Storage)),
        };
        let result = async {
            let client = self.client(provider).await?;
            let sender = NetworkPolicySender::new(&self.policy);
            let access_token = ensure_fresh_access_token(
                self.db.pool(),
                self.credentials.as_ref(),
                &sender,
                &provider.endpoints(),
                &client,
                provider.kind(),
                &email,
            )
            .await
            .map_err(|e| classify(&e, provider, true))?;
            Ok::<_, CalendarProblem>(match provider {
                CalendarProvider::Google => self.sync_google(&email, &access_token).await,
                CalendarProvider::Microsoft => self.sync_microsoft(&email, &access_token).await,
            })
        }
        .await;
        let outcome = result.unwrap_or_else(sync_failure);
        Ok(self.record_sync(provider, &email, outcome).await)
    }

    /// Meetings opening is the only automatic trigger. Each provider makes its
    /// decision independently; holding the guard through the decision prevents
    /// two concurrent opens from both starting a request.
    pub(super) async fn sync_if_stale(&self) -> CmdResult<Vec<ProviderSync>> {
        let mut results = Vec::new();
        for provider in PROVIDERS {
            let (freshness, _, has_selected) = provider_freshness(&self.db, provider).await?;
            let skipped = if !freshness.connected {
                Some(SyncSkip::NotConnected)
            } else if !has_selected {
                Some(SyncSkip::NoSelectedCalendars)
            } else if let Some(guard) = self
                .control(provider)
                .try_acquire(CalendarOperation::Syncing)
            {
                let elapsed = self
                    .control(provider)
                    .attempt_clock()
                    .as_ref()
                    .map(Instant::elapsed);
                let persisted = freshness.last_attempt_at.as_deref().and_then(parse_instant);
                if is_fresh(elapsed, persisted, Utc::now()) {
                    Some(SyncSkip::Fresh)
                } else {
                    let _notify = self.notify_on_completion();
                    let outcome = self.sync_guarded(provider, guard).await?;
                    results.push(ProviderSync {
                        provider,
                        outcome: Some(outcome),
                        skipped: None,
                    });
                    continue;
                }
            } else {
                Some(SyncSkip::Busy)
            };
            results.push(ProviderSync {
                provider,
                outcome: None,
                skipped,
            });
        }
        Ok(results)
    }

    async fn sync_google(&self, email: &str, access_token: &Secret) -> SyncOutcome {
        if let Err(message) = self.prepare_snapshot(CalendarProvider::Google, email).await {
            return SyncOutcome::Failed {
                message,
                problem: Some(CalendarProblem::Storage),
            };
        }
        let (start, end) = snapshot_window();
        let calendars = match google::fetch_calendar_list(&self.policy, access_token).await {
            Ok(list) => list,
            Err(err) => {
                return SyncOutcome::Failed {
                    problem: Some(classify_sync(&err)),
                    message: problem_message(classify_sync(&err)),
                }
            }
        };
        for entry in &calendars {
            if let Err(err) =
                calendars_repo::upsert_google_calendar(self.db.pool(), email, entry).await
            {
                return SyncOutcome::Failed {
                    problem: Some(CalendarProblem::Storage),
                    message: fail("could not save the calendar list", err),
                };
            }
        }
        let keep_ids: Vec<String> = calendars.iter().map(|c| c.id.clone()).collect();
        if let Err(err) = calendars_repo::prune_calendars(
            self.db.pool(),
            CalendarProviderKind::Google,
            email,
            &keep_ids,
        )
        .await
        {
            // A prune failure must not report Completed while a calendar the
            // provider no longer lists is still sitting here locally.
            return SyncOutcome::Failed {
                problem: Some(CalendarProblem::Storage),
                message: fail("could not remove calendars no longer listed", err),
            };
        }

        let rows = match calendars_repo::list_calendars(
            self.db.pool(),
            CalendarProviderKind::Google,
            email,
        )
        .await
        {
            Ok(rows) => rows,
            Err(err) => {
                return SyncOutcome::Failed {
                    problem: Some(CalendarProblem::Storage),
                    message: fail("could not read the calendar list", err),
                }
            }
        };

        sync_selected_calendars(rows, |calendar_id| async move {
            self.sync_google_events(&calendar_id, access_token, &start, &end)
                .await
        })
        .await
    }

    async fn sync_google_events(
        &self,
        calendar_id: &str,
        access_token: &Secret,
        start: &chrono::DateTime<chrono::Utc>,
        end: &chrono::DateTime<chrono::Utc>,
    ) -> Result<(u32, u32, usize), CalendarProblem> {
        let snapshot = google::fetch_window(&self.policy, access_token, calendar_id, start, end)
            .await
            .map_err(|e| classify_sync(&e))?;
        self.commit_snapshot(CalendarProvider::Google, calendar_id, start, end, snapshot)
            .await
    }

    async fn sync_microsoft(&self, email: &str, access_token: &Secret) -> SyncOutcome {
        if let Err(message) = self
            .prepare_snapshot(CalendarProvider::Microsoft, email)
            .await
        {
            return SyncOutcome::Failed {
                message,
                problem: Some(CalendarProblem::Storage),
            };
        }
        let (start, end) = snapshot_window();
        let calendars = match microsoft::fetch_calendars(&self.policy, access_token).await {
            Ok(list) => list,
            Err(err) => {
                return SyncOutcome::Failed {
                    problem: Some(classify_sync(&err)),
                    message: problem_message(classify_sync(&err)),
                }
            }
        };
        for entry in &calendars {
            if let Err(err) =
                calendars_repo::upsert_microsoft_calendar(self.db.pool(), email, entry).await
            {
                return SyncOutcome::Failed {
                    problem: Some(CalendarProblem::Storage),
                    message: fail("could not save the calendar list", err),
                };
            }
        }
        let keep_ids: Vec<String> = calendars.iter().map(|c| c.id.clone()).collect();
        if let Err(err) = calendars_repo::prune_calendars(
            self.db.pool(),
            CalendarProviderKind::Microsoft,
            email,
            &keep_ids,
        )
        .await
        {
            // A prune failure must not report Completed while a calendar the
            // provider no longer lists is still sitting here locally.
            return SyncOutcome::Failed {
                problem: Some(CalendarProblem::Storage),
                message: fail("could not remove calendars no longer listed", err),
            };
        }

        let rows = match calendars_repo::list_calendars(
            self.db.pool(),
            CalendarProviderKind::Microsoft,
            email,
        )
        .await
        {
            Ok(rows) => rows,
            Err(err) => {
                return SyncOutcome::Failed {
                    problem: Some(CalendarProblem::Storage),
                    message: fail("could not read the calendar list", err),
                }
            }
        };

        sync_selected_calendars(rows, |calendar_id| async move {
            self.sync_microsoft_events(&calendar_id, access_token, &start, &end)
                .await
        })
        .await
    }

    async fn sync_microsoft_events(
        &self,
        calendar_id: &str,
        access_token: &Secret,
        start: &chrono::DateTime<chrono::Utc>,
        end: &chrono::DateTime<chrono::Utc>,
    ) -> Result<(u32, u32, usize), CalendarProblem> {
        let snapshot = microsoft::fetch_window(&self.policy, access_token, calendar_id, start, end)
            .await
            .map_err(|e| classify_sync(&e))?;
        self.commit_snapshot(
            CalendarProvider::Microsoft,
            calendar_id,
            start,
            end,
            snapshot,
        )
        .await
    }

    /// Apply the version gate before even fetching the calendar list. Purging
    /// includes unselected calendars and events outside the new window: those
    /// rows were written before UTC and decline filtering were guaranteed.
    /// A database read failure is treated as missing history so the gate can
    /// repair the bookkeeping record; only this account's history survives a
    /// version-zero upgrade. Undecodable settings already read as `Ok(None)`.
    pub(super) async fn prepare_snapshot(
        &self,
        provider: CalendarProvider,
        email: &str,
    ) -> CmdResult<()> {
        let key = last_sync_key(provider);
        let previous = match settings::get::<SyncRecord>(self.db.pool(), key).await {
            Ok(record) => record,
            Err(_) => {
                tracing::warn!(key, "could not read the previous calendar sync result");
                None
            }
        };
        if previous
            .as_ref()
            .is_some_and(|r| r.snapshot_version == 1 && r.account.as_deref() == Some(email))
            && cache_is_bound(&self.db, provider, email).await?
        {
            return Ok(());
        }
        let mut record = previous
            .filter(|r| r.account.as_deref() == Some(email))
            .unwrap_or_else(|| SyncRecord {
                at: chrono::Utc::now().to_rfc3339(),
                outcome: SyncOutcome::Failed {
                    problem: None,
                    message: "The first sync after an update did not finish.".to_owned(),
                },
                account: None,
                snapshot_version: 0,
                last_success_at: None,
            });
        record.account = Some(email.to_owned());
        record.snapshot_version = 1;
        let mut tx = self
            .db
            .pool()
            .begin()
            .await
            .map_err(|e| fail("could not start cache purge", e))?;
        events_repo::purge_account_on(&mut *tx, provider.kind(), email)
            .await
            .map_err(|e| fail("could not purge the old calendar cache", e))?;
        calendars_repo::bind_cache_on(&mut *tx, provider.wire_str(), email)
            .await
            .map_err(|e| fail("could not bind the calendar cache", e))?;
        settings::set_on(&mut *tx, last_sync_key(provider), &record)
            .await
            .map_err(|e| fail("could not record the snapshot version", e))?;
        tx.commit()
            .await
            .map_err(|e| fail("could not commit cache purge", e))?;
        Ok(())
    }

    /// Fetching is complete before entering this method. Each calendar commits
    /// independently so another calendar's network failure cannot undo it.
    pub(super) async fn commit_snapshot(
        &self,
        provider: CalendarProvider,
        calendar_id: &str,
        start: &chrono::DateTime<chrono::Utc>,
        end: &chrono::DateTime<chrono::Utc>,
        snapshot: kw_calendar_core::sync_support::WindowSnapshot,
    ) -> Result<(u32, u32, usize), CalendarProblem> {
        let removed = events_repo::replace_window(
            self.db.pool(),
            provider.wire_str(),
            calendar_id,
            start,
            end,
            &snapshot.rows,
            &snapshot.keep_ids,
        )
        .await
        .map_err(|_| CalendarProblem::Storage)?;
        calendars_repo::set_sync_token(self.db.pool(), provider.kind(), calendar_id, None)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        Ok((
            u32::try_from(snapshot.rows.len()).unwrap_or(u32::MAX),
            u32::try_from(removed).unwrap_or(u32::MAX),
            snapshot.keep_ids.len(),
        ))
    }

    pub(super) async fn record_sync(
        &self,
        provider: CalendarProvider,
        email: &str,
        outcome: SyncOutcome,
    ) -> SyncOutcome {
        let key = last_sync_key(provider);
        let previous = match settings::get::<SyncRecord>(self.db.pool(), key).await {
            Ok(record) => record,
            Err(_) => {
                // A database read failure is missing bookkeeping history; the
                // new sync result is still worth writing without it.
                tracing::warn!(key, "could not read the previous calendar sync result");
                None
            }
        }
        .filter(|r| r.account.as_deref() == Some(email));
        let now = chrono::Utc::now().to_rfc3339();
        let full_success = matches!(&outcome, SyncOutcome::Completed { calendar_errors, .. } if calendar_errors.is_empty());
        // A failed token attempt for a new account must not relabel another
        // account's version-one record and accidentally bypass the purge, or
        // inherit that account's last successful sync.
        let version = previous.as_ref().map_or(0, |r| r.snapshot_version);
        let record = SyncRecord {
            at: now.clone(),
            outcome: outcome.clone(),
            account: Some(email.to_owned()),
            snapshot_version: version,
            last_success_at: if full_success {
                Some(now)
            } else {
                previous.and_then(|r| r.last_success_at)
            },
        };
        if let Err(err) = settings::set(self.db.pool(), last_sync_key(provider), &record).await {
            tracing::warn!(error = %err, "could not record the calendar sync result");
            return sync_failure(CalendarProblem::Storage);
        }
        outcome
    }
}

/// Keep partial success accounting identical for both providers. The callback
/// returns only after a whole calendar snapshot committed, so an incomplete
/// fetch contributes an error and cannot inflate either event counter.
pub(super) async fn sync_selected_calendars<F, Fut>(
    rows: Vec<calendars_repo::CalendarRow>,
    mut sync: F,
) -> SyncOutcome
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<(u32, u32, usize), CalendarProblem>>,
{
    let mut upserted = 0;
    let mut removed = 0;
    let mut errors = Vec::new();
    for row in rows.into_iter().filter(|r| r.is_selected) {
        match sync(row.id).await {
            Ok((u, r, unreadable)) => {
                upserted += u;
                removed += r;
                if unreadable > 0 {
                    errors.push(time_error(&row.summary, unreadable));
                }
            }
            Err(problem) => errors.push(format!("{}: {}", row.summary, problem_message(problem))),
        }
    }
    SyncOutcome::Completed {
        events_upserted: upserted,
        events_removed: removed,
        calendar_errors: errors,
    }
}

/// Freeze bounds once per sync, avoiding moving edges between calendars/pages.
fn snapshot_window() -> (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) {
    let now = chrono::Utc::now();
    (
        now - chrono::Duration::hours(24),
        now + chrono::Duration::days(30),
    )
}

pub(super) fn time_error(calendar: &str, count: usize) -> String {
    let noun = if count == 1 { "event" } else { "events" };
    format!("{count} {noun} in {calendar} had a time that could not be read")
}
