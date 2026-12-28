//! Pump live audio and retain completed speech through errors and cancellation.

use super::*;

/// A failed provider can still supply usable text. Report both together so
/// Stop can identify the fallback and retain the original audio.
pub(super) fn pump_result(
    joined: Result<PumpResult, tokio::task::JoinError>,
) -> (MeetingTranscript, Option<String>) {
    match joined {
        Ok(Ok(transcript)) => (transcript, None),
        // The provider's own words. Since `MeetingError::ProviderFault` exists
        // that includes what the provider said was wrong, rather than what our
        // own send call complained about afterwards. Through
        // `live_transcript_ended` so that the sentence the indicator showed
        // mid-meeting and the sentence the outcome ends with are the same one.
        // The recorder is irrelevant on this arm: the error came from the
        // provider, and it is what the user needs to read.
        Ok(Err(failure)) => (
            failure.retained,
            Some(live_transcript_ended(Err(&failure.error), None)),
        ),
        // A panic in the pump, or the task being aborted. Neither should happen;
        // both used to leave the screen stuck on "Recording" for ever.
        Err(err) => (
            MeetingTranscript::default(),
            Some(format!("the transcription task failed: {err}.")),
        ),
    }
}

/// The sentence a meeting that could not be transcribed ends with.
///
/// The recording leads, because it is the artefact that cannot be recreated and
/// the note can be rebuilt from it by hand. Same shape as the one failure
/// message that already existed, in `keep`, for a note that could not be saved.
pub(super) fn failed_message(recording_path: &str, reason: &str) -> String {
    format!(
        "The recording is at {recording_path} but the meeting could not be transcribed: {reason}"
    )
}

/// Why the live transcription is no longer running, in the words a screen uses.
///
/// One formatter for the two places that need the sentence -- the announcement
/// the moment it happens, and [`pump_result`] at Stop -- so the indicator and
/// the outcome cannot describe one failure two ways. Pure, so the sentence can
/// be checked with no `AppHandle` in sight.
///
/// **The `Ok` arm is the one worth reading twice.** The pump returns `Ok` when
/// the audio channel closes, and at Stop that is exactly what is supposed to
/// happen -- `close_recorder` drops the sender. Reaching here with `Ok` instead
/// means the channel closed with no Stop behind it, and `record` has no path
/// that ends by itself: it returns on `Finish`, on `Cancel`, and on the command
/// channel disconnecting, all three of which run only after `stop` or `cancel`
/// has taken the session. So this arm means the recording thread panicked, and
/// the recording has stopped along with the transcription.
///
/// That is the one case where [`MeetingState::RecordingWithoutTranscript`] is
/// wrong in its first word, and it is reported anyway, because the alternative
/// is the silence this whole change exists to end -- and because the sentence,
/// which is what a person actually reads, says the true thing. Filed as
/// KNEG-116 rather than left here: a fifth state for a case reachable only by a
/// panic was more machinery than the fact justified, and that is a judgement
/// somebody should be able to revisit.
pub(super) fn live_transcript_ended(
    outcome: Result<(), &MeetingError>,
    recorder: Option<RecorderEnd>,
) -> String {
    match (outcome, recorder) {
        // The thread's own account, which is the sentence this used to have to
        // hedge. Before KNEG-116 every `Ok` arm read "the recording thread
        // stopped" whether it had returned or unwound, because a closed audio
        // channel looks the same either way.
        (Ok(()), Some(RecorderEnd::Panicked)) => {
            "the recording thread stopped unexpectedly, so nothing further is being recorded \
             or transcribed. What was captured before it stopped is still on disk, and Stop \
             will transcribe it."
                .to_owned()
        }
        (Ok(()), Some(RecorderEnd::OnPurpose)) => {
            "the recording finished, so nothing further is being recorded or transcribed."
                .to_owned()
        }
        // The guard has not run yet. Reachable only in the instant between the
        // sender dropping and the thread's frame unwinding past it, and the
        // old wording is right for exactly that: something ended, and this does
        // not yet know what.
        (Ok(()), None) => {
            "the recording thread stopped, so nothing further is being recorded or transcribed."
                .to_owned()
        }
        // A whole sentence already, and not about a connection.
        (Err(MeetingError::LiveAudio(reason)), _) => reason.to_string(),
        (Err(err), _) => format!("{err}."),
    }
}

/// What to say about a session that has not been stopped.
///
/// `announced` is whether the pump's ending has been recorded; `pump_finished`
/// is whether the task has ended at all.
///
/// **The second is not redundant, and the ordering is why.** The announcement
/// is written by the pump's own task *before* it returns, so the join handle
/// cannot report `is_finished` first. "Finished, and nothing announced" therefore
/// means exactly one thing: the task panicked, or it was aborted. There is no
/// sentence for that -- a panic has no provider behind it -- and the screen
/// should still not claim a transcript is being produced.
///
/// KNEG-95 named `status()` not consulting `pump.is_finished()` as part of the
/// gap. This is that, narrowed to the case the fault cell cannot cover.
pub(super) const fn live_state(
    announced: bool,
    pump_finished: bool,
    recorder: Option<RecorderEnd>,
) -> MeetingState {
    // First, because it is the strongest claim available: the thread said so
    // itself. `announced` and `pump_finished` are both about the transcription,
    // and neither can tell whether anything is still being recorded.
    if matches!(recorder, Some(RecorderEnd::Panicked)) {
        return MeetingState::Stalled;
    }
    if announced || pump_finished {
        MeetingState::RecordingWithoutTranscript
    } else {
        MeetingState::Recording
    }
}

/// Whether the session found under the lock is the one this ending belongs to.
///
/// Pure, and the whole of the local race it settles. The lifecycle state refuses
/// a second meeting while the first is finishing, but this task should still
/// identify its own session rather than relying on a separate lock's policy.
///
/// Identity is the cell itself rather than a counter, because the cell is
/// already per-session and already shared with exactly the task that needs it.
pub(super) fn is_this_session<T>(
    found: Option<&Arc<OnceLock<T>>>,
    mine: &Arc<OnceLock<T>>,
) -> bool {
    found.is_some_and(|cell| Arc::ptr_eq(cell, mine))
}

/// Say that the live transcription has ended, if the meeting is still running.
///
/// **The lock is the arbiter.** `stop` and `cancel` take the session out under
/// it, so holding it while both deciding and emitting is what keeps this from
/// overwriting `Finishing` with a state the user would then be stuck looking at
/// until the whole-file pass returned. Emitting after releasing the lock would
/// reopen exactly that window.
///
/// No deadlock with `stop`: it takes the session in one statement and drops the
/// guard before it awaits this task, so the lock is free by the time it does.
///
/// `start` holds the guard across its whole body, and that turns out to be the
/// other half of the ordering. A provider that refuses on the first chunk ends
/// the pump while `start` is still running, and this task then waits -- so
/// `start`'s own `emit_state(Recording)` lands first and this one lands after
/// it. Blocked on the lock is the correct place for it to be: the answer is the
/// same one, delivered in an order the screen can follow.
pub(super) async fn announce_transcript_ended(
    live: &Mutex<Option<Live>>,
    shell: &dyn MeetingShell,
    mine: &Arc<OnceLock<TranscriptFailure>>,
    failure: TranscriptFailure,
) {
    let held = live.lock().await;
    if !is_this_session(held.as_ref().map(|live| &live.transcript_failure), mine) {
        // Stop or Discard already took the session, so this ending is the one
        // that was asked for. `pump_result` reports it from there.
        return;
    }

    tracing::error!(
        reason = %failure.reason,
        "the live transcription ended while the meeting was still recording"
    );
    let _ = mine.set(failure);
    let recorder = held
        .as_ref()
        .and_then(|session| session.recorder_end.get().copied());
    shell.state(live_state(true, true, recorder));
}

/// Interrupt even an in-flight provider operation. Dropping the sender (normal
/// Stop) is not cancellation; only an explicit signal discards transcription.
pub(super) async fn until_cancelled<T>(
    work: impl std::future::Future<Output = T>,
    cancellation: oneshot::Receiver<()>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = async {
            if cancellation.await.is_err() {
                std::future::pending::<()>().await;
            }
        } => None,
        result = work => Some(result),
    }
}

pub(super) async fn cancel_provider(provider: &mut dyn MeetingTranscriptionProvider) {
    match tokio::time::timeout(std::time::Duration::from_secs(2), provider.cancel()).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => tracing::warn!(error = %err, "provider cancellation failed"),
        Err(_) => tracing::warn!("provider cancellation timed out; dropping its sockets"),
    }
}

pub(super) struct PumpFailure {
    pub(super) error: MeetingError,
    pub(super) retained: MeetingTranscript,
}

pub(super) type PumpResult = Result<MeetingTranscript, Box<PumpFailure>>;

pub(super) async fn pump(
    mut provider: Box<dyn MeetingTranscriptionProvider>,
    session_rate: u32,
    audio: kw_meeting_core::feed::Receiver,
    mut events: mpsc::UnboundedReceiver<TranscriptEvent>,
    shell: Arc<dyn MeetingShell>,
    cancellation: oneshot::Receiver<()>,
    language_updates: Option<tokio::sync::watch::Sender<bool>>,
) -> PumpResult {
    use futures::FutureExt;
    let stats = audio.stats();
    let result = {
        let deliver = std::panic::AssertUnwindSafe(audio.deliver(provider.as_mut(), session_rate))
            .catch_unwind();
        let work = until_cancelled(deliver, cancellation);
        tokio::pin!(work);
        let mut listening = true;
        loop {
            tokio::select! {
                biased;
                result = &mut work => break result,
                () = stats.language_changed() => {
                    if let Some(writer)=&language_updates {writer.send_replace(false);}
                    shell.plan_changed();
                },
                event = events.recv(), if listening => match event {
                    Some(event) => shell.transcript(&event),
                    None => listening = false,
                }
            }
        }
    };
    // Bound the final flush even if a failed socket reader is still producing.
    events.close();
    while let Ok(event) = events.try_recv() {
        shell.transcript(&event);
    }
    let report = |detail: &str| MeetingError::Disconnected {
        provider: "meeting".to_owned(),
        detail: detail.into(),
    };
    let result = match result {
        Some(Ok(result)) => result,
        Some(Err(_)) => Err(report("The transcriber shut down unexpectedly.")),
        None => Err(report("cancelled by the user")),
    };
    match result {
        Ok(mut transcript) => {
            transcript.gaps = transcript.gaps.saturating_add(stats.gaps());
            Ok(transcript)
        }
        Err(error) => {
            let mut retained = provider.take_retained();
            retained.gaps = retained.gaps.saturating_add(stats.gaps());
            cancel_provider(provider.as_mut()).await;
            Err(Box::new(PumpFailure { error, retained }))
        }
    }
}
