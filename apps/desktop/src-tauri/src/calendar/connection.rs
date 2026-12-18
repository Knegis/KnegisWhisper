//! Sign-in, account confirmation, connection replacement and cleanup.

use super::*;

impl CalendarRuntime {
    pub(super) async fn confirm_account_identity(
        &self,
        provider: CalendarProvider,
        email: &str,
    ) -> Result<(), CalendarProblem> {
        if kw_notes_core::people::normalise_email(email).is_none()
            || email.chars().any(char::is_control)
        {
            return Err(CalendarProblem::InvalidResponse);
        }
        let previous = self
            .read_previous_account(provider)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        if previous
            .as_deref()
            .is_some_and(|old| old.eq_ignore_ascii_case(email))
        {
            return Ok(());
        }
        let confirm = self
            .confirm_account
            .as_ref()
            .ok_or(CalendarProblem::Cancelled)?;
        if confirm(previous.as_deref(), email).await.unwrap_or(false) {
            Ok(())
        } else {
            Err(CalendarProblem::Cancelled)
        }
    }
}

impl CalendarRuntime {
    pub(super) async fn client(
        &self,
        provider: CalendarProvider,
    ) -> Result<OAuthClientConfig, CalendarProblem> {
        let custom_id = settings::get::<String>(self.db.pool(), client_id_key(provider))
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        let secret = read_custom_secret(self.credentials.as_ref(), provider)
            .map_err(|_| CalendarProblem::Storage)?;
        match calendar_clients::resolve(provider.kind(), custom_id.as_deref(), secret) {
            ClientChoice::Custom(client) | ClientChoice::AppOwned(client) => Ok(client),
            ClientChoice::Missing => Err(CalendarProblem::ClientMisconfigured),
        }
    }

    /// The account currently on file as connected for `provider`, if any.
    ///
    /// A read failure is propagated as `Err`, never folded into `Ok(None)`.
    /// Grant installation reads it before writing a credential so its one
    /// transaction can remove the previous account and queue the actual old
    /// slot. A read failure must never silently skip that replacement work.
    pub(super) async fn read_previous_account(
        &self,
        provider: CalendarProvider,
    ) -> CmdResult<Option<String>> {
        settings::get::<String>(self.db.pool(), account_key(provider))
            .await
            .map_err(|e| fail("could not read the previously connected account", e))
    }

    /// Consent and discovery perform no local grant writes. Installation has one
    /// SQLite commit point and compensates the preceding credential write.
    pub async fn connect(&self, provider: CalendarProvider) -> CmdResult<ConnectOutcome> {
        let _notify = self.notify_on_completion();
        let _guard = self
            .control(provider)
            .acquire(CalendarOperation::Connecting)?;
        let outcome = self.connect_inner(provider).await;
        Ok(match outcome {
            Ok(connected) => connected,
            Err(CalendarProblem::AccessDenied) => ConnectOutcome::Denied {
                reason: "access_denied".to_owned(),
            },
            Err(problem) => ConnectOutcome::Failed { problem },
        })
    }

    pub(super) async fn connect_inner(
        &self,
        provider: CalendarProvider,
    ) -> Result<ConnectOutcome, CalendarProblem> {
        self.process_cleanup(provider).await?;
        let client = self.client(provider).await?;
        let endpoints = provider.endpoints();
        let receiver = LoopbackReceiver::bind()
            .await
            .map_err(|e| classify_redirect(&e))?;
        let pending =
            begin_authorization(&endpoints, &client, &receiver.redirect_uri(CALLBACK_PATH))
                .map_err(|e| classify(&e, provider, false))?;
        let (send, mut cancel) = tokio::sync::oneshot::channel();
        {
            let mut state = self.control(provider).state();
            state.cancel = Some(send);
            state.pending_sign_in = Some(PendingSignIn {
                authorize_url: pending.authorize_url.clone(),
                browser_opened: true,
            });
        }
        let browser_opened = match self.browser_opener {
            Some(open) => open(&pending.authorize_url).is_ok(),
            None => tokio::select! {
                _ = &mut cancel => return Err(CalendarProblem::Cancelled),
                result = open_in_browser(&pending.authorize_url) => result.is_ok(),
            },
        };
        if let Some(pending) = &mut self.control(provider).state().pending_sign_in {
            pending.browser_opened = browser_opened;
        }
        if !browser_opened {
            tracing::warn!(
                "could not open the calendar sign-in browser; waiting for manual sign-in"
            );
        }
        let callback = tokio::select! {
            biased;
            _ = &mut cancel => return Err(CalendarProblem::Cancelled),
            callback = receiver.receive_matching(REDIRECT_WAIT, CALLBACK_PATH, |cb| pending.accepts_callback(cb)) => callback.map_err(|e| classify_redirect(&e))?,
        };
        self.control(provider).state().pending_sign_in = None;
        let sender = NetworkPolicySender::new(&self.policy);
        let tokens = tokio::select! {
            biased;
            _ = &mut cancel => return Err(CalendarProblem::Cancelled),
            tokens = complete_authorization(&pending, &callback, &endpoints, &client, &sender) =>
                tokens.map_err(|e| classify(&e, provider, false))?,
        };
        let discovery = async {
            match provider {
                CalendarProvider::Google => {
                    let list = google::fetch_calendar_list(&self.policy, &tokens.access_token)
                        .await
                        .map_err(|e| classify_sync(&e))?;
                    let email = google::primary_email(&list)
                        .ok_or(CalendarProblem::InvalidResponse)?
                        .to_owned();
                    Ok((email, GrantCalendars::Google(list)))
                }
                CalendarProvider::Microsoft => {
                    let list = microsoft::fetch_calendars(&self.policy, &tokens.access_token)
                        .await
                        .map_err(|e| classify_sync(&e))?;
                    let email = microsoft::account_owner_email(&list)
                        .ok_or(CalendarProblem::InvalidResponse)?
                        .to_owned();
                    Ok((email, GrantCalendars::Microsoft(list)))
                }
            }
        };
        let (email, calendars) = tokio::select! {
            biased;
            _ = &mut cancel => return Err(CalendarProblem::Cancelled),
            result = discovery => result?,
        };
        tokio::select! {
            biased;
            _ = &mut cancel => return Err(CalendarProblem::Cancelled),
            result = self.confirm_account_identity(provider, &email) => result?,
        };
        {
            // Close cancellation atomically with checking for an already accepted
            // request. From here the local grant commit must finish its undo work.
            let mut state = self.control(provider).state();
            state.cancel.take();
            if cancel.try_recv().is_ok() {
                return Err(CalendarProblem::Cancelled);
            }
        }
        self.install_grant(provider, &email, &tokens, client.client_id(), &calendars)
            .await
    }

    pub(super) fn cancel_connect(&self, provider: CalendarProvider) {
        if let Some(cancel) = self.control(provider).state().cancel.take() {
            let _ = cancel.send(());
        }
    }

    pub(super) async fn cleanup_refs(
        &self,
        provider: CalendarProvider,
    ) -> Result<Vec<String>, CalendarProblem> {
        settings::get_or(self.db.pool(), cleanup_key(provider), Vec::<String>::new())
            .await
            .map_err(|_| CalendarProblem::Storage)
    }

    /// Retain failed deletions durably. A live row always wins over a stale cleanup
    /// entry, including a reconnect reusing a slot whose earlier deletion failed.
    /// Callers hold the provider guard throughout the read/delete/write sequence.
    pub(super) async fn process_cleanup(
        &self,
        provider: CalendarProvider,
    ) -> Result<(), CalendarProblem> {
        let refs = self.cleanup_refs(provider).await?;
        if refs.is_empty() {
            return Ok(());
        }
        let rows = tokens_repo::list(self.db.pool(), provider.kind())
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        let remaining: Vec<String> = refs
            .into_iter()
            .filter(|name| {
                if rows.iter().any(|(_, row)| row.token_ref == *name) {
                    return false;
                }
                let Some(key) = credentials::account_grant_ref(provider.kind(), name) else {
                    return false;
                };
                !matches!(
                    self.credentials.delete(&key),
                    Ok(()) | Err(kw_security::CredentialError::NotFound(_))
                )
            })
            .collect();
        settings::set(self.db.pool(), cleanup_key(provider), &remaining)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        if !remaining.is_empty() {
            tracing::warn!(
                provider = provider.wire_str(),
                count = remaining.len(),
                "calendar credential cleanup remains pending"
            );
        }
        Ok(())
    }

    /// The sole grant commit. All metadata and cleanup intentions become visible
    /// together; credential-store undo never touches the old account's slot.
    pub(super) async fn install_grant(
        &self,
        provider: CalendarProvider,
        email: &str,
        tokens: &kw_calendar_core::TokenSet,
        client_id: &str,
        calendars: &GrantCalendars,
    ) -> Result<ConnectOutcome, CalendarProblem> {
        let previous = self
            .read_previous_account(provider)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        let new_row = tokens_repo::read(self.db.pool(), provider.kind(), email)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        let old_row = if let Some(previous) = &previous {
            tokens_repo::read(self.db.pool(), provider.kind(), previous)
                .await
                .map_err(|_| CalendarProblem::Storage)?
        } else {
            None
        };
        let slot =
            credentials::token_ref_for(provider.kind(), email).ok_or(CalendarProblem::Storage)?;
        let same_slot = new_row.as_ref().is_some_and(|r| r.token_ref == slot.slot())
            || old_row.as_ref().is_some_and(|r| r.token_ref == slot.slot());
        let restore = if same_slot {
            match self.credentials.get(&slot) {
                Ok(secret) => Some(secret),
                Err(kw_security::CredentialError::NotFound(_)) => None,
                Err(_) => return Err(CalendarProblem::Storage),
            }
        } else {
            None
        };
        let mut cleanup = self.cleanup_refs(provider).await?;
        for row in new_row.iter().chain(old_row.iter()) {
            if row.token_ref != slot.slot() && !cleanup.contains(&row.token_ref) {
                cleanup.push(row.token_ref.clone());
            }
        }
        cleanup.retain(|name| name != slot.slot());
        let secret = credentials::grant_secret(tokens, client_id)
            .map_err(|e| classify(&e, provider, false))?;
        self.credentials.set(&slot, &secret).map_err(|error| {
            // The one failure here a person can't diagnose from the screen:
            // "Could not save or read calendar data" covers every storage
            // step. The credential error names the store's reason (a size
            // limit, a locked store), never the secret. A grant too long for
            // one Windows entry was exactly this, until kw_security split it.
            tracing::warn!(provider = provider.wire_str(), error = %error, "could not store the calendar grant");
            CalendarProblem::Storage
        })?;
        let commit = async {
            let mut tx = self
                .db
                .pool()
                .begin()
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            tokens_repo::upsert_on(
                &mut *tx,
                provider.kind(),
                email,
                slot.slot(),
                tokens.expires_at,
                &tokens.scope,
            )
            .await
            .map_err(|_| CalendarProblem::Storage)?;
            // Purge before an overlapping calendar id can move to the new owner.
            if let Some(previous) = previous.as_deref().filter(|old| *old != email) {
                events_repo::purge_account_on(&mut *tx, provider.kind(), previous)
                    .await
                    .map_err(|_| CalendarProblem::Storage)?;
                calendars_repo::prune_calendars_on(&mut *tx, provider.kind(), previous, &[])
                    .await
                    .map_err(|_| CalendarProblem::Storage)?;
                tokens_repo::delete_on(&mut *tx, provider.kind(), previous)
                    .await
                    .map_err(|_| CalendarProblem::Storage)?;
            }
            let mut keep = Vec::new();
            match calendars {
                GrantCalendars::Google(list) => {
                    for entry in list {
                        calendars_repo::upsert_google_calendar_on(&mut *tx, email, entry)
                            .await
                            .map_err(|_| CalendarProblem::Storage)?;
                        keep.push(entry.id.clone());
                    }
                }
                GrantCalendars::Microsoft(list) => {
                    for entry in list {
                        calendars_repo::upsert_microsoft_calendar_on(&mut *tx, email, entry)
                            .await
                            .map_err(|_| CalendarProblem::Storage)?;
                        keep.push(entry.id.clone());
                    }
                }
            }
            calendars_repo::prune_calendars_on(&mut *tx, provider.kind(), email, &keep)
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            events_repo::purge_account_on(&mut *tx, provider.kind(), email)
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            settings::set_on(&mut *tx, account_key(provider), &email)
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            calendars_repo::bind_cache_on(&mut *tx, provider.wire_str(), email)
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            settings::remove_on(&mut *tx, last_sync_key(provider))
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            settings::set_on(&mut *tx, cleanup_key(provider), &cleanup)
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            tx.commit().await.map_err(|_| CalendarProblem::Storage)?;
            Ok::<_, CalendarProblem>(keep.len())
        }
        .await;
        let count = match commit {
            Ok(count) => count,
            Err(problem) => {
                let restored = same_slot
                    && restore
                        .as_ref()
                        .is_some_and(|old| self.credentials.set(&slot, old).is_ok());
                if !restored {
                    let deleted = matches!(
                        self.credentials.delete(&slot),
                        Ok(()) | Err(kw_security::CredentialError::NotFound(_))
                    );
                    if !deleted {
                        // The transaction rolled back: reread its original list rather
                        // than publishing any of the failed replacement's deletions.
                        let queued = async {
                            let mut refs = self.cleanup_refs(provider).await?;
                            if !refs.iter().any(|name| name == slot.slot()) {
                                refs.push(slot.slot().to_owned());
                            }
                            settings::set(self.db.pool(), cleanup_key(provider), &refs)
                                .await
                                .map_err(|_| CalendarProblem::Storage)
                        }
                        .await;
                        if queued.is_err() {
                            tracing::warn!(
                                slot = slot.slot(),
                                "could not delete or queue the uncommitted calendar credential"
                            );
                        }
                    }
                    if same_slot && previous.as_deref() == Some(email) {
                        tracing::warn!("the previous calendar credential could not be restored; reconnection is required");
                        return Err(CalendarProblem::ReconnectRequired);
                    }
                }
                return Err(problem);
            }
        };
        self.process_cleanup(provider).await?;
        Ok(ConnectOutcome::Connected {
            account_email: email.to_owned(),
            calendars: u32::try_from(count).unwrap_or(u32::MAX),
        })
    }

    /// Disconnect only the account named by the setting, never leftover rows.
    /// Queue the row's actual slot in the same commit that stops referencing it.
    pub async fn disconnect(&self, provider: CalendarProvider) -> CmdResult<()> {
        let _notify = self.notify_on_completion();
        let _guard = self.control(provider).acquire(CalendarOperation::Idle)?;
        let Some(email) = self.read_previous_account(provider).await? else {
            return Ok(());
        };
        self.process_cleanup(provider)
            .await
            .map_err(problem_message)?;
        self.remove_account(provider, &email, true)
            .await
            .map_err(problem_message)
    }

    pub(super) async fn remove_leftover(
        &self,
        provider: CalendarProvider,
        email: &str,
    ) -> CmdResult<()> {
        let _notify = self.notify_on_completion();
        let _guard = self.control(provider).acquire(CalendarOperation::Idle)?;
        if self.read_previous_account(provider).await?.as_deref() == Some(email) {
            return Err("Use Disconnect to remove the connected account.".to_owned());
        }
        self.process_cleanup(provider)
            .await
            .map_err(problem_message)?;
        self.remove_account(provider, email, false)
            .await
            .map_err(problem_message)
    }

    pub(super) async fn remove_account(
        &self,
        provider: CalendarProvider,
        email: &str,
        connected: bool,
    ) -> Result<(), CalendarProblem> {
        let row = tokens_repo::read(self.db.pool(), provider.kind(), email)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        if row.is_none() && !connected {
            return Ok(());
        }
        let mut cleanup = self.cleanup_refs(provider).await?;
        if let Some(row) = row {
            if !cleanup.contains(&row.token_ref) {
                cleanup.push(row.token_ref);
            }
        }
        if !connected {
            if let Some(active) = self
                .read_previous_account(provider)
                .await
                .map_err(|_| CalendarProblem::Storage)?
            {
                if let Some(row) = tokens_repo::read(self.db.pool(), provider.kind(), &active)
                    .await
                    .map_err(|_| CalendarProblem::Storage)?
                {
                    // Old aliases can share a native slot. Removing an alias does
                    // not stop the active row referencing it, so never queue it.
                    cleanup.retain(|name| name != &row.token_ref);
                }
            }
        }
        let mut tx = self
            .db
            .pool()
            .begin()
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        tokens_repo::delete_on(&mut *tx, provider.kind(), email)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        events_repo::purge_account_on(&mut *tx, provider.kind(), email)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        calendars_repo::prune_calendars_on(&mut *tx, provider.kind(), email, &[])
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        if connected {
            calendars_repo::clear_cache_binding_on(&mut *tx, provider.wire_str())
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            settings::remove_on(&mut *tx, account_key(provider))
                .await
                .map_err(|_| CalendarProblem::Storage)?;
            settings::remove_on(&mut *tx, last_sync_key(provider))
                .await
                .map_err(|_| CalendarProblem::Storage)?;
        }
        settings::set_on(&mut *tx, cleanup_key(provider), &cleanup)
            .await
            .map_err(|_| CalendarProblem::Storage)?;
        tx.commit().await.map_err(|_| CalendarProblem::Storage)?;
        self.process_cleanup(provider).await
    }
}
