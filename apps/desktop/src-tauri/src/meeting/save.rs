//! Compose and save stopped, discarded, and recovered meetings.
use super::*;

/// What a finished meeting's note takes from its session, besides the
/// transcript: the title, the plan it was started with, and what was typed.
#[derive(Debug)]
pub(super) struct SaveAs {
    pub(super) title: String,
    pub(super) plan: MeetingPlan,
    pub(super) notes: String,
    /// The model chosen for this meeting, for its whole-recording pass.
    pub(super) whole_pass_model: Option<String>,
    pub(super) languages: Vec<kw_meeting_core::language::Change>,
    pub(super) language_notice: Option<String>,
}

#[cfg(test)]
pub(super) async fn create_meeting_note(
    db: &Db,
    note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: Option<(&str, f64)>,
) -> Result<(i64, bool), kw_storage::StorageError> {
    create_meeting_note_labelling(db, note, plan, recording, None).await
}

/// Save a meeting's note in the folder its plan chose: the one place every
/// way a meeting is saved creates its note (KNEG-365). The second value is
/// whether the chosen folder was left out because it no longer exists.
///
/// **The save never fails because of the folder.** `notes.folder_id`
/// references `folders`, and the foreign key is enforced, so a folder deleted
/// since Start would refuse the note outright. The folder is looked up first,
/// and one deleted between that lookup and the insert is the same refusal a
/// step later, so the insert is tried once more with no folder.
///
/// `recording` saves the note and attaches its WAV in one transaction, as
/// recovery needs, and as Stop tries first (KNEG-599); Stop falls back to the
/// note alone, so a failed attachment never costs the note.
/// Queue the note's speaker labels with it when
/// `speakers` asks for them (`kw_notes_core::speaker_labels`).
pub(super) async fn create_meeting_note_labelling(
    db: &Db,
    note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: Option<(&str, f64)>,
    speakers: Option<kw_notes_core::speaker_labels::Request>,
) -> Result<(i64, bool), kw_storage::StorageError> {
    create_meeting_note_inner(db, note, plan, recording, speakers, None).await
}

// Provisional and final saves use the same calendar, participants and folder policy.
pub(super) async fn apply_metadata(
    db: &Db,
    note: &mut kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
) {
    note.calendar_event_id = plan.calendar.as_ref().map(|event| event.event_id.clone());
    if note.participants.is_none() {
        if let Some(event) = plan
            .calendar
            .as_ref()
            .filter(|event| !event.participants.is_empty())
        {
            // Participants contain only optional strings, so encoding has no
            // fallible provider-specific values, just as for the transcript.
            note.participants = serde_json::to_string(&event.participants).ok();
        }
    }
    note.folder_id = match kw_notes_core::notes::existing_folder(db.pool(), plan.folder_id).await {
        Ok(found) => found,
        // Unknown rather than gone: the insert below says which.
        Err(error) => {
            tracing::warn!(%error, "could not look up the meeting's folder");
            plan.folder_id
        }
    };
}

async fn create_meeting_note_inner(
    db: &Db,
    mut note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: Option<(&str, f64)>,
    speakers: Option<kw_notes_core::speaker_labels::Request>,
    provisional_key: Option<&str>,
) -> Result<(i64, bool), kw_storage::StorageError> {
    apply_metadata(db, &mut note, plan).await;
    let id = match insert_meeting_note(db, &note, recording, speakers, provisional_key).await {
        Err(error) if note.folder_id.is_some() && error.is_foreign_key_violation() => {
            tracing::warn!(%error, "the meeting's folder was deleted as its note was saved");
            note.folder_id = None;
            insert_meeting_note(db, &note, recording, speakers, provisional_key).await?
        }
        result => result?,
    };
    Ok((id, plan.folder_id.is_some() && note.folder_id.is_none()))
}

async fn insert_meeting_note(
    db: &Db,
    note: &kw_notes_core::notes::NewNote,
    recording: Option<(&str, f64)>,
    speakers: Option<kw_notes_core::speaker_labels::Request>,
    provisional_key: Option<&str>,
) -> Result<i64, kw_storage::StorageError> {
    match provisional_key {
        Some(key) => kw_notes_core::provisional::create(db.pool(), note, key).await,
        None => {
            kw_notes_core::notes::create_with_voices(
                db.pool(),
                note,
                recording,
                &kw_notes_core::known_voices::Analysis::default(),
                speakers,
            )
            .await
        }
    }
}

/// The note saved before the whole pass, and the folder answer kept for Stop.
#[derive(Debug)]
pub(super) struct Provisional {
    pub(super) storage_key: String,
    pub(super) note_id: i64,
    pub(super) folder_missing: bool,
}

pub(super) fn compose_provisional(
    save: &SaveAs,
    finished: &Finished,
    transcript: &MeetingTranscript,
    provider_id: &str,
) -> Option<kw_notes_core::notes::NewNote> {
    let saved = SavedTranscript {
        segments: notes::running_segments(transcript),
        notice: None,
        partial_note: None,
        from_partials: true,
        used_streaming: false,
    };
    let mut details = if saved.segments.is_empty() {
        "(Saved when the meeting was stopped, before the recording had been transcribed. This note holds what was typed during the meeting. If this note still says so once the meeting has finished saving, the application closed first: press Recover on this recording under Meetings to add the transcript to this note.)"
    } else {
        "(Saved when the meeting was stopped, before the whole recording had been transcribed. The transcript is the running one from during the meeting. If this note still says so once the meeting has finished saving, the application closed first: press Recover on this recording under Meetings to transcribe the whole recording into this note.)"
    }.to_owned();
    let languages = language::describe(&save.languages, finished.duration_seconds);
    if let Some(notice) = &save.language_notice {
        details.push_str(&format!("\n\n{notice}"));
    }
    if !languages.is_empty() {
        details.push_str("\n\n");
        details.push_str(&languages);
    }
    // The captions ended at the first failed write, so their times are right.
    append_unwritten(&mut details, finished.unwritten.as_ref(), false);
    append_lost_sources(&mut details, finished);
    append_delivery_facts(
        &mut details,
        finished.mic_delivered,
        finished.system_delivered,
    );
    compose_note(
        save.title.clone(),
        &save.notes,
        &saved.segments,
        &details,
        finished.duration_seconds,
        transcribed_by(provider_id, &saved).as_ref(),
    )
}

/// A failed early save leaves Stop's existing save after the pass available.
pub(super) async fn save_provisional(
    db: &Db,
    save: &SaveAs,
    finished: &Finished,
    transcript: &MeetingTranscript,
    provider_id: &str,
) -> Option<Provisional> {
    let note = compose_provisional(save, finished, transcript, provider_id)?;
    save_pending_note(db, &save.plan, note, &finished.path).await
}

pub(super) async fn save_pending_note(
    db: &Db,
    plan: &MeetingPlan,
    note: kw_notes_core::notes::NewNote,
    recording: &std::path::Path,
) -> Option<Provisional> {
    let Some(storage_key) = crate::recordings::storage_key_for(recording) else {
        tracing::warn!("could not save the provisional meeting note: invalid recording key");
        return None;
    };
    match create_meeting_note_inner(db, note, plan, None, None, Some(&storage_key)).await {
        Ok((note_id, folder_missing)) => Some(Provisional {
            storage_key,
            note_id,
            folder_missing,
        }),
        Err(error) => {
            tracing::warn!(%error, "could not save the provisional meeting note");
            None
        }
    }
}

fn completion(note: &kw_notes_core::notes::NewNote) -> kw_notes_core::provisional::Completion {
    kw_notes_core::provisional::Completion {
        transcript: note.transcript.clone(),
        recording_details: note.recording_details.clone(),
        transcribed_by: note.transcribed_by.clone(),
        audio_duration_seconds: note.audio_duration_seconds,
    }
}

/// Complete the note saved at Stop, and attach its recording, in one
/// transaction (KNEG-599). The claim on the recording goes only with the
/// attachment: a note completed and then left unattached, by an error or by
/// the application ending, was a recording nothing linked to its note, and
/// Recover made a second note from it. When this fails, nothing is written,
/// and the claim points Recover at the same note.
pub(super) async fn complete_stopped(
    db: &Db,
    provisional: &Provisional,
    note: &kw_notes_core::notes::NewNote,
    finished: &Finished,
    removal: Option<RecordingRemoval>,
    label_speakers: bool,
) -> Result<Option<Stopped>, kw_storage::StorageError> {
    let speakers = stopped_speakers(label_speakers, removal);
    if !kw_notes_core::provisional::complete(
        db.pool(),
        &provisional.storage_key,
        provisional.note_id,
        &completion(note),
        Some((&provisional.storage_key, finished.duration_seconds)),
        speakers,
    )
    .await?
    {
        return Ok(None);
    }
    Ok(Some(
        settle_stopped(
            db,
            provisional.note_id,
            provisional.folder_missing,
            &finished.path,
            Link::Attached,
            removal,
            speakers.is_some(),
        )
        .await,
    ))
}

fn stopped_speakers(
    label_speakers: bool,
    removal: Option<RecordingRemoval>,
) -> Option<kw_notes_core::speaker_labels::Request> {
    label_speakers.then_some(kw_notes_core::speaker_labels::Request {
        recognize: true,
        delete_recording: removal == Some(RecordingRemoval::Deleted),
    })
}

/// A stopped meeting's note, and what is to become of its recording: what
/// `keep` saves once its transcript is chosen, apart so it can be tested
/// without a running meeting. `gaps` is the live transcript's
/// ([`MeetingTranscript::gaps`]), `live_failure` why the live transcription
/// stopped, when it did, and `made_by` where `saved` was transcribed. `None`
/// when there is nothing to keep.
pub(super) fn compose_stopped(
    save: &SaveAs,
    finished: &Finished,
    saved: &SavedTranscript,
    gaps: u32,
    live_failure: Option<&str>,
    made_by: Option<&kw_notes_core::TranscribedBy>,
) -> Option<(kw_notes_core::notes::NewNote, Option<RecordingRemoval>)> {
    let segments = &saved.segments;
    let from_partials = saved.from_partials;
    let mut recording_details = language::describe(&save.languages, finished.duration_seconds);
    if let Some(notice) = &save.language_notice {
        recording_details.push_str(&format!("\n\n{notice}"));
    }
    if let Some(reason) = &saved.partial_note {
        recording_details.push_str(&format!("\n\n{reason}"));
    } else if from_partials && !segments.is_empty() {
        recording_details.push_str(
            "\n\n(The whole-recording pass produced no usable text. This is the running \
             transcript from during the meeting and may be incomplete.)",
        );
    }
    if let Some(reason) = live_failure.filter(|_| !segments.is_empty()) {
        // Said in the note rather than only in a log, for the same reason
        // `from_partials` is: a transcript that came about differently from
        // how the reader expects should say so. The last one is the good case
        // -- the whole-recording pass ran afterwards over the complete audio,
        // so nothing is missing from what follows.
        let recovery = if saved.partial_note.is_some() {
            "The recording was only partially transcribed."
        } else if from_partials {
            "The whole-recording recovery also failed; the saved live transcript may be incomplete."
        } else if finished.unwritten.is_some() {
            "This note is the whole-recording pass, which ran afterwards over the recording."
        } else {
            "This note is the whole-recording pass, which ran afterwards over the complete audio."
        };
        recording_details.push_str(&format!(
            "\n\n(The live transcription stopped early: {reason} {recovery})"
        ));
    }
    if let Some(notice) = &saved.notice {
        recording_details.push_str(&format!("\n\n({})", notice.message()));
    }
    if gaps > 0 && from_partials {
        recording_details.push_str(&format!(
            "\n\n({gaps} stretch(es) of speech may be missing. The transcriber fell behind, \
             reached its retention limit, or received captions without an utterance identity.)"
        ));
    }
    append_unwritten(
        &mut recording_details,
        finished.unwritten.as_ref(),
        !segments.is_empty() && !from_partials,
    );
    append_lost_sources(&mut recording_details, finished);
    append_delivery_facts(
        &mut recording_details,
        finished.mic_delivered,
        finished.system_delivered,
    );

    if segments.is_empty() {
        recording_details.push_str("\n\nNothing was transcribed from the recording; this note holds only what was typed during the meeting.");
    }

    let removal = removal::recording_removal(
        save.plan.delete_recording,
        !segments.is_empty(),
        from_partials
            || save.language_notice.is_some()
            || matches!(saved.notice, Some(notes::PassNotice::TimingMismatch)),
    );

    let note = compose_note(
        save.title.clone(),
        save.notes.as_str(),
        segments,
        recording_details.trim(),
        finished.duration_seconds,
        made_by,
    )?;
    Some((note, removal))
}

/// How a stopped meeting's note and its recording are held together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Attached,
    /// Not attached, but Recover completes this note (KNEG-625).
    Claimed,
    /// Neither could be saved with the note. Recover makes a second one.
    None,
}

/// What a stopped meeting's save made of its note and its recording.
#[derive(Debug)]
pub(super) struct Stopped {
    pub(super) note_id: i64,
    pub(super) folder_missing: bool,
    pub(super) recording_attached: bool,
    /// The recording is not attached, and Recover will add it to this note.
    pub(super) recovery_completes_note: bool,
    pub(super) recording_removal: Option<RecordingRemoval>,
    pub(super) recording_removal_error: Option<String>,
    /// Speaker labels are queued for the note. A recording that was to be
    /// deleted is deleted once they are done, so `recording_removal` is
    /// `None` until then.
    pub(super) speaker_labels_pending: bool,
}

/// Save a stopped meeting's note, attach its recording, then tidy beside it:
/// the tail of `keep`, apart so it can be tested over a temporary directory.
///
/// In that order, and each step only after the one before it worked. The
/// typed notes' sidecar goes once the note holds them. The plan goes only
/// once the recording is attached: a recording left with no note is offered
/// under Interrupted, and its plan names, files and deletes the note
/// recovered from it. Deletion (`removal`) comes last, after the attachment,
/// so a crash before it leaves a recording a note owns rather than one
/// offered for recovery a second time.
///
/// With `label_speakers`, the note's speaker labels are queued with it and
/// the deletion waits for them: they are worked out from the recording.
#[cfg(test)]
pub(super) async fn save_stopped(
    db: &Db,
    note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: &std::path::Path,
    duration_seconds: f64,
    removal: Option<RecordingRemoval>,
) -> Result<Stopped, kw_storage::StorageError> {
    save_stopped_labelling(db, note, plan, recording, duration_seconds, removal, false).await
}

pub(super) async fn save_stopped_labelling(
    db: &Db,
    note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: &std::path::Path,
    duration_seconds: f64,
    removal: Option<RecordingRemoval>,
    label_speakers: bool,
) -> Result<Stopped, kw_storage::StorageError> {
    let speakers = stopped_speakers(label_speakers, removal);
    let (note_id, folder_missing, link) =
        save_with_recording(db, note, plan, recording, duration_seconds, speakers).await?;
    Ok(settle_stopped(
        db,
        note_id,
        folder_missing,
        recording,
        link,
        removal,
        speakers.is_some(),
    )
    .await)
}

const UNLINKED: &str = "(The recording could not be added to this note. Press Recover on this recording under Meetings to transcribe it again and add it here. The note is not summarised, and its speakers are not labelled, until then.)";

/// The note and its recording together, so nothing can end between them
/// (KNEG-599). When that fails, the note with a claim on its recording, so
/// Recover completes this note rather than making a second one (KNEG-625).
/// When even that fails, the note alone: a failed attachment never costs the
/// note, and its recording is offered under Interrupted.
async fn save_with_recording(
    db: &Db,
    note: kw_notes_core::notes::NewNote,
    plan: &MeetingPlan,
    recording: &std::path::Path,
    duration_seconds: f64,
    speakers: Option<kw_notes_core::speaker_labels::Request>,
) -> Result<(i64, bool, Link), kw_storage::StorageError> {
    if let Some(key) = crate::recordings::storage_key_for(recording) {
        match create_meeting_note_labelling(
            db,
            note.clone(),
            plan,
            Some((&key, duration_seconds)),
            speakers,
        )
        .await
        {
            Ok((id, folder_missing)) => return Ok((id, folder_missing, Link::Attached)),
            Err(error) => {
                tracing::error!(%error, "could not save the meeting note with its recording");
            }
        }
        let mut claimed = note.clone();
        let details = claimed.recording_details.get_or_insert_default();
        if !details.is_empty() {
            details.push_str("\n\n");
        }
        details.push_str(UNLINKED);
        if let Some(saved) = save_pending_note(db, plan, claimed, recording).await {
            return Ok((saved.note_id, saved.folder_missing, Link::Claimed));
        }
    } else {
        tracing::error!("could not attach the meeting recording: invalid storage key");
    }
    let (id, folder_missing) =
        create_meeting_note_labelling(db, note, plan, None, speakers).await?;
    Ok((id, folder_missing, Link::None))
}

// Sidecar cleanup and deletion follow either way of saving the note.
async fn settle_stopped(
    db: &Db,
    note_id: i64,
    folder_missing: bool,
    recording: &std::path::Path,
    link: Link,
    removal: Option<RecordingRemoval>,
    speakers: bool,
) -> Stopped {
    let recording_attached = link == Link::Attached;
    let (recording_removal, recording_removal_error) = if recording_attached {
        draft::remove_sidecars(recording);
        if speakers {
            // The job holds the deletion until it has read the recording.
            (None, None)
        } else {
            removal::remove_recording(db, note_id, recording, removal).await
        }
    } else {
        draft::remove_sidecar(recording);
        if speakers && link == Link::None {
            // Nothing to work the labels out from: say so on the note now,
            // rather than leave it waiting for a recording it will not get.
            if let Err(error) =
                kw_notes_core::speaker_labels::fail_unattached(db.pool(), note_id).await
            {
                tracing::warn!(%error, note_id, "could not settle the note's speaker labels");
            }
        }
        (None, None)
    };
    Stopped {
        note_id,
        folder_missing,
        recording_attached,
        recovery_completes_note: link == Link::Claimed,
        recording_removal,
        recording_removal_error,
        speaker_labels_pending: speakers && recording_attached,
    }
}

/// Save a recovered meeting, named, filed and kept or deleted by the plan
/// beside its recording, then remove both sidecars. With no plan, the
/// recording is kept or deleted by today's setting. Its title falls back to
/// when the recording started, read from its name, and to now when the name
/// says nothing.
#[cfg(test)]
pub(super) async fn save_recovered(
    db: &Db,
    recording: &std::path::Path,
    storage_key: &str,
    notes: &str,
    segments: &[kw_notes_core::transcript::Segment],
    details: &str,
    duration: f64,
) -> Result<MeetingOutcome, String> {
    save_recovered_labelling(
        db,
        recording,
        storage_key,
        notes,
        segments,
        details,
        duration,
        RecoveredAudio::Complete,
        None,
    )
    .await
}

pub(super) enum RecoveredAudio {
    Complete,
    LabelSpeakers,
    Incomplete,
    /// Keep the audio, but the transcript is the full recording pass.
    TimingMismatch,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn save_recovered_labelling(
    db: &Db,
    recording: &std::path::Path,
    storage_key: &str,
    notes: &str,
    segments: &[kw_notes_core::transcript::Segment],
    details: &str,
    duration: f64,
    audio: RecoveredAudio,
    provisional_note_id: Option<i64>,
) -> Result<MeetingOutcome, String> {
    claimed_recovery_failure(recording, provisional_note_id, segments, None)?;
    let plan = match draft::read_plan(recording) {
        Some(plan) => plan,
        None => MeetingPlan {
            delete_recording: delete_recordings(db).await?,
            ..MeetingPlan::default()
        },
    };
    let started = recording_started_at(storage_key).unwrap_or_else(chrono::Local::now);
    // Recovery's transcript is always the whole-recording pass, over all the
    // audio there is: never the running one.
    let partial = matches!(audio, RecoveredAudio::Incomplete);
    let removal = removal::recording_removal(
        plan.delete_recording,
        !segments.is_empty(),
        partial || matches!(audio, RecoveredAudio::TimingMismatch),
    );
    let details = details.to_owned();
    // That pass is this computer's.
    let note = compose_note(
        note_title(plan.title.as_deref(), started),
        notes,
        segments,
        &details,
        duration,
        crate::transcribed_by::with_live_provider("local", plan.live_provider_id.as_deref())
            .as_ref(),
    )
    .ok_or("The recovered meeting had no content")?;
    // Known voices are not matched on a recovered meeting, as before.
    let speakers = matches!(audio, RecoveredAudio::LabelSpeakers).then_some(
        kw_notes_core::speaker_labels::Request {
            recognize: false,
            delete_recording: removal == Some(RecordingRemoval::Deleted),
        },
    );
    let (note_id, folder_missing) = if let Some(id) = provisional_note_id {
        if let Some(recovered) = kw_notes_core::provisional::recover_conflict(
            db.pool(),
            storage_key,
            id,
            &note,
            duration,
            speakers,
        )
        .await
        .map_err(|e| format!("Could not preserve both recordings: {e}"))?
        {
            (recovered, false)
        } else {
            let completed = kw_notes_core::provisional::complete(
            db.pool(),
            storage_key,
            id,
            &completion(&note),
            Some((storage_key, duration)),
            speakers,
        )
        .await
        .map_err(|error| format!("Could not save the recovered meeting: {error}. Its note is unchanged, and the recording remains available for another attempt."))?;
            if !completed {
                return Err("The recording changed during recovery. Refresh Meetings.".into());
            }
            (id, false)
        }
    } else {
        create_meeting_note_labelling(db, note, &plan, Some((storage_key, duration)), speakers)
            .await
            .map_err(|error| {
                format!(
                    "Could not save the recovered meeting: {error}. The recording remains at {} and typed notes remain at {}",
                    recording.display(),
                    draft::sidecar_path(recording).display()
                )
            })?
    };
    draft::remove_sidecars(recording);
    let (recording_removal, recording_removal_error) = if speakers.is_some() {
        // The job holds the deletion until it has read the recording.
        (None, None)
    } else {
        removal::remove_recording(db, note_id, recording, removal).await
    };
    Ok(MeetingOutcome::Saved {
        note_id,
        speaker_labels_pending: speakers.is_some(),
        duration_seconds: duration,
        recording_path: recording.display().to_string(),
        recording_attached: true,
        recovery_completes_note: false,
        gaps: 0,
        reconnects: 0,
        transcript_is_partials: partial,
        language_notice: None,
        folder_missing,
        recording_removal,
        recording_removal_error,
        // The file on disk is all there is to recover, so nothing is known
        // of audio a failed write lost from it.
        unwritten_seconds: 0.0,
    })
}

/// A claimed note already holds the typed notes, so a failed pass writes nothing.
pub(super) fn claimed_recovery_failure(
    recording: &std::path::Path,
    note_id: Option<i64>,
    segments: &[kw_notes_core::transcript::Segment],
    error: Option<&str>,
) -> Result<(), String> {
    if note_id.is_some() && (segments.is_empty() || error.is_some()) {
        let reason = error.unwrap_or("no speech was transcribed");
        return Err(format!("The whole recording at {} could not be transcribed: {reason}. Its note is unchanged, and the recording remains available for another attempt.", recording.display()));
    }
    Ok(())
}

/// A meeting's note, or `None` when there is nothing to keep. `transcribed_by`
/// is where `segments` were made (KNEG-368), and is kept only with them: a
/// note of typed notes alone has no transcript to say it of.
pub(super) fn compose_note(
    title: String,
    notes: &str,
    segments: &[kw_notes_core::transcript::Segment],
    recording_details: &str,
    duration_seconds: f64,
    transcribed_by: Option<&kw_notes_core::TranscribedBy>,
) -> Option<kw_notes_core::notes::NewNote> {
    if notes.trim().is_empty() && segments.is_empty() {
        return None;
    }
    let transcribed = !segments.is_empty();
    Some(kw_notes_core::notes::NewNote {
        calendar_event_id: None,
        title,
        content: notes.trim_end().to_owned(),
        recording_details: Some(recording_details.to_owned()),
        note_type: Some("meeting".into()),
        folder_id: None,
        transcript: transcribed
            .then(|| serde_json::to_string(segments).ok())
            .flatten(),
        participants: None,
        audio_duration_seconds: Some(duration_seconds),
        transcribed_by: transcribed_by
            .filter(|_| transcribed)
            .and_then(kw_notes_core::TranscribedBy::to_json),
    })
}

/// Say in the note that its recording lost audio to a failed write
/// (KNEG-603), and, when the transcript was made from that recording, that
/// the transcript lost it too.
pub(super) fn append_unwritten(
    content: &mut String,
    unwritten: Option<&Unwritten>,
    transcript_from_recording: bool,
) {
    let Some(unwritten) = unwritten else {
        return;
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let seconds = unwritten.seconds.round().max(1.0) as u64;
    let amount = if seconds == 1 {
        "About 1 second".to_owned()
    } else {
        format!("About {seconds} seconds")
    };
    content.push_str(&format!(
        "\n\n({amount} of audio could not be written to the recording file, so the recording is missing them and is that much shorter than the meeting."
    ));
    if transcript_from_recording {
        content.push_str(
            " The transcript was made from the recording, so it is missing them too, and its times after them are early.",
        );
    }
    content.push_str(&format!(
        " The first failed write said: {})",
        unwritten.first_error
    ));
}

/// Say in the note when the microphone stopped before the meeting did
/// (KNEG-708), and when the sound output could not be recorded (KNEG-733).
/// Silence in the recording would otherwise read as a quiet room.
pub(super) fn append_lost_sources(content: &mut String, finished: &Finished) {
    if let Some(at) = finished.lost.microphone {
        content.push_str(&format!(
            "\n\n(The microphone stopped {} into the recording, as it does when its device is disconnected. What it would have heard after that may be missing.)",
            clock(at)
        ));
    }
    let mut stretches: Vec<String> = finished
        .system_gaps
        .iter()
        .map(|&(from, to)| (clock(from), clock(to)))
        .map(|(from, to)| {
            if from == to {
                format!("at about {from}")
            } else {
                format!("from about {from} to {to}")
            }
        })
        .collect();
    if let Some(from) = finished.lost.system_audio {
        stretches.push(format!("from about {} to the end", clock(from)));
    }
    if !stretches.is_empty() {
        content.push_str(&format!(
            "\n\n(The computer's sound output could not be recorded {}. Anything played on it then, such as the other participants, is missing.)",
            stretches.join(" and ")
        ));
    }
}

/// A place in the recording, in minutes and seconds.
fn clock(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Preserve what each capture delivered in the note that outlives the session.
///
/// The whole-recording pass reads a mixed WAV, so its segments cannot recover
/// which source contributed. The recorder has already measured the two facts;
/// dropping them only on the successful path made a complete-looking note out
/// of a meeting where one source may have contributed nothing.
pub(super) fn append_delivery_facts(content: &mut String, mic: Delivered, system: Delivered) {
    content.push_str("\n\nRecording sources:\n- Microphone: ");
    content.push_str(mic.note_fact());
    content.push_str(".\n- System audio: ");
    content.push_str(system.note_fact());
    content.push('.');
}
