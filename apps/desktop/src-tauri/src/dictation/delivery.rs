//! External insertion and the guarded history record for a dictation.

use super::*;

/// Puts text at the cursor by borrowing the clipboard.
#[derive(Debug)]
pub struct ClipboardInserter {
    inserter:
        Option<TextInserter<SystemClipboard, Box<dyn kw_platform::insertion::PasteKeystroke>>>,
}

impl ClipboardInserter {
    /// Build one, or `None` where this platform has no synthetic paste.
    ///
    /// `None` rather than a no-op: a caller that gets it must tell the user text
    /// insertion will not work here, instead of pasting into the void.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inserter: kw_platform::paste_keystroke().map(|keystroke| {
                TextInserter::new(
                    SystemClipboard,
                    keystroke,
                    kw_platform::insertion::restore_delay(),
                )
            }),
        }
    }

    /// Whether text insertion is possible on this platform at all.
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        self.inserter.is_some()
    }
}

impl Default for ClipboardInserter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Inserter for ClipboardInserter {
    async fn insert(&self, text: &str) -> Result<InsertionResult, DictationError> {
        let Some(inserter) = &self.inserter else {
            return Err(DictationError::Insertion(InsertionFailure::Unsupported));
        };

        let insertion = inserter.insert(text).await.map_err(|err| {
            DictationError::Insertion(match err {
                kw_platform::PlatformError::Clipboard(_) => InsertionFailure::Clipboard,
                kw_platform::PlatformError::PreserveImage
                | kw_platform::PlatformError::DirectInputUnavailable => {
                    InsertionFailure::PreservedImage
                }
                kw_platform::PlatformError::Unsupported(_) => InsertionFailure::Unsupported,
                _ => InsertionFailure::Destination,
            })
        })?;

        Ok(InsertionResult {
            clipboard_restored: matches!(
                insertion.clipboard,
                kw_platform::insertion::ClipboardRestore::Restored
                    | kw_platform::insertion::ClipboardRestore::NothingToRestore
            ),
        })
    }
}

/* ------------------------------------------------------------------ history */

/// Writes history rows, when history is switched on.
#[derive(Debug)]
pub struct DbHistory {
    db: Db,
}

/// The settings key that switches history off.
///
/// On by default, and read per dictation by [`DbHistory::enabled`], so switching
/// it off stops the next thing said from being written down rather than taking
/// effect after a relaunch.
///
/// **Switching it off writes nothing new and removes nothing.** Rows already in
/// the table stay until `history_clear` deletes them. The distinction matters
/// because the two controls sit next to each other on the Dictation screen and
/// sound alike; the screen says which is which, and so does this.
///
/// Until 2026-08-31 nothing could set this key. The gate was honoured on every
/// write and the only way past it was to edit SQLite by hand -- the third
/// instance of the same pattern in this repo, after the four hotkeys that
/// registered and dispatched nowhere and `keep_raw_text` below.
pub const HISTORY_ENABLED_KEY: &str = "history.enabled";

/// The settings key that keeps the pre-cleanup transcript.
///
/// Off by default: it stores a second copy of what someone said, and the point
/// of cleanup is that the tidy version is the one wanted. Switched on, a history
/// row that carries a raw text is proof cleanup changed something -- which is
/// the question a bench check on 2026-08-28 needed a second transcriber to
/// answer, because this setting existed in `kw_app_core` and had no way in.
pub const KEEP_RAW_TEXT_KEY: &str = "history.keepRawText";

impl DbHistory {
    #[must_use]
    pub const fn new(db: Db) -> Self {
        Self { db }
    }
}

pub(crate) async fn read_history_enabled(db: &Db) -> Result<bool, String> {
    kw_storage::settings::get_strict(db.pool(), HISTORY_ENABLED_KEY)
        .await
        .map(|saved| saved.unwrap_or(true))
        .map_err(|error| format!("Could not read the dictation history setting: {error}"))
}

/// A finished dictation as its history row.
fn history_row(entry: HistoryEntry) -> transcriptions::NewTranscription {
    // A dictation cut short says so on its row (KNEG-602). Only on a
    // completed one: a failed row's message is why it failed.
    let cut_short = entry.kept_minutes.filter(|_| !entry.failed);
    transcriptions::NewTranscription {
        text: entry.text,
        raw_text: entry.raw_text,
        has_audio: false,
        audio_duration_ms: entry.duration_ms,
        provider: entry.provider,
        model: entry.model,
        error_message: entry
            .error
            .or_else(|| cut_short.map(kw_app_core::dictation::kept_note)),
        error_code: cut_short.map(|_| transcriptions::CUT_SHORT.to_owned()),
        route_kind: Some("dictation".to_owned()),
    }
}

#[async_trait::async_trait]
impl History for DbHistory {
    async fn enabled(&self) -> bool {
        read_history_enabled(&self.db).await.unwrap_or(false)
    }

    async fn keep_raw_text(&self) -> bool {
        // Read per dictation, like `enabled` above, so switching it on applies
        // to the next thing said rather than after a relaunch.
        kw_storage::settings::get_or(self.db.pool(), KEEP_RAW_TEXT_KEY, false)
            .await
            .unwrap_or(false)
    }

    async fn stage_delivery(&self, entry: &HistoryEntry) -> Option<i64> {
        if !self.enabled().await {
            return None;
        }
        let row = transcriptions::NewTranscription {
            text: entry.text.clone(),
            raw_text: entry.raw_text.clone(),
            audio_duration_ms: entry.duration_ms,
            provider: entry.provider.clone(),
            model: entry.model.clone(),
            error_message: Some(
                "Paste was not confirmed. Check the destination before copying this transcript."
                    .into(),
            ),
            error_code: Some(transcriptions::DELIVERY_UNCONFIRMED.to_owned()),
            route_kind: Some("dictation".into()),
            ..Default::default()
        };
        transcriptions::record_dictation(
            self.db.pool(),
            &row,
            transcriptions::Status::Failed,
            HISTORY_ENABLED_KEY,
            KEEP_RAW_TEXT_KEY,
        )
        .await
        .ok()
        .flatten()
    }

    async fn finish_delivery(&self, id: i64, entry: HistoryEntry) -> Option<i64> {
        let (status, message, code) = if entry.failed {
            (transcriptions::Status::Failed, entry.error, None)
        } else {
            (
                transcriptions::Status::Completed,
                entry.kept_minutes.map(kw_app_core::dictation::kept_note),
                entry.kept_minutes.map(|_| transcriptions::CUT_SHORT),
            )
        };
        // Idempotent compare-and-set. Never recreate a row after the user
        // clears history, and never retry the external paste.
        for attempt in 0..2 {
            match transcriptions::finish_delivery(
                self.db.pool(),
                id,
                status,
                message.as_deref(),
                code,
            )
            .await
            {
                Ok(true) => return Some(id),
                Ok(false) => break,
                Err(_) if attempt == 0 => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await
                }
                Err(_) => tracing::warn!("Could not confirm dictation delivery in history"),
            }
        }
        let row = transcriptions::get(self.db.pool(), id)
            .await
            .ok()
            .flatten()?;
        // A failed paste is still recoverable from the unconfirmed row.
        // On success only report an id if the delivery was actually recorded.
        (row.text == entry.text && (entry.failed || row.status == status.as_str())).then_some(id)
    }

    async fn recover(&self, id: i64, entry: HistoryEntry) -> Option<i64> {
        match transcriptions::recover_dictation(
            self.db.pool(),
            id,
            &history_row(entry),
            HISTORY_ENABLED_KEY,
            KEEP_RAW_TEXT_KEY,
        )
        .await
        {
            Ok(updated) => updated.then_some(id),
            Err(err) => {
                // The text is offered for copying either way.
                tracing::error!(error = %err, "could not update the failed history row");
                None
            }
        }
    }

    async fn record(&self, entry: HistoryEntry) -> Option<i64> {
        let status = if entry.failed {
            transcriptions::Status::Failed
        } else {
            transcriptions::Status::Completed
        };
        let row = history_row(entry);

        match transcriptions::record_dictation(
            self.db.pool(),
            &row,
            status,
            HISTORY_ENABLED_KEY,
            KEEP_RAW_TEXT_KEY,
        )
        .await
        {
            Ok(id) => id,
            Err(err) => {
                // Not fatal: the text is already at the cursor. Losing the
                // history row is a smaller harm than failing the dictation.
                tracing::error!(error = %err, "could not write the history row");
                None
            }
        }
    }
}
