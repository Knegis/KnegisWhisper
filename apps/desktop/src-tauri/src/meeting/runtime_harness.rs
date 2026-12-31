//! The meeting runtime harness: the real [`MeetingRuntime`] driven through
//! Start, Stop, Discard, Recover and exit, with everything it does to the
//! world under a test's control.
//!
//! **What runs is the application's own code**: the lifecycle and its locks,
//! the recorder thread's loop with its writer and mix ([`super::recorder`]),
//! the pump, the save policy, the SQL against a real database file, the file
//! paths and the recovery scanner. What the harness supplies, through
//! [`super::seams`] and [`super::shell`], is what a test can't have:
//! microphones, a provider, a whole-recording engine and a window. Each of
//! those stops at a named [`Gate`] that a test can hold and let go, so an
//! ordering is asserted rather than hoped for, and each records what it did in
//! one [`Trace`]. The trace holds no audio and no typed text: only steps,
//! counts, and the synthetic words a test chose for its provider.
//!
//! The original assertions reproduced the faults at fcf9898. Each fix changes
//! its assertion, retaining the ordering and fault controls.
//!
//! **Nothing here can hang the suite.** Every wait a test makes is bounded
//! ([`LIMIT`]); a test that fails drops its [`Harness`], which lets every gate
//! go and tells the recorder thread its session is gone, so no thread or task
//! is left blocked behind it. The heartbeat test explicitly checks which
//! waits free up the executor on a single-threaded runtime.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as sync_mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kw_audio_core::{LevelMeter, LevelReader, OutputRole, Track};
use kw_meeting_core::{
    AudioChunk, AudioSource, Client, MeetingError, MeetingProviderCapabilities,
    MeetingProviderConfig, MeetingTranscript, MeetingTranscriptionProvider, TranscriptEvent,
};
use kw_platform::meeting_detect::{CallSignal, Detected};
use kw_storage::Db;
use tokio::sync::{mpsc, watch, Notify};

use super::finalisation::{FinalisationUpdate, Stage};
use super::notes::WholePass;
use super::recorder::{
    self, Devices, Levels, LostSources, PendingRecorder, RecorderCommand, RecordingFile, Source,
    WriteFailure,
};
use super::seams::{BuildProvider, OpenRecorder, Seams, TranscribeWhole};
use super::shell::{MeetingShell, WindowChange, WindowReport};
use super::{
    draft, recovery, CalendarLinkChoice, MeetingOutcome, MeetingPlan, MeetingRuntime, MeetingState,
    Offer, ProviderBuild, Sources,
};
use crate::meeting_window::Mode;

mod sustained;

/// KNEG-708: a headset unplugged mid-meeting was only written to the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_microphone_lost_mid_meeting_is_said_while_recording_and_in_the_note() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(3).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    assert_eq!(h.rig.count(|step| *step == Step::PlanChanged), 0);

    h.rig.edit(|script| {
        script.mic_lost = true;
        script.mic_per_drain = 0;
    });
    h.drain(4).await;
    h.rig
        .until("the windows to be told", |steps| {
            steps.contains(&Step::PlanChanged)
        })
        .await;
    let status = h.runtime.status().await;
    assert_eq!(status.state, MeetingState::Recording, "the rest goes on");
    let at = status.lost_sources.microphone.expect("lost");
    assert!((3.0..=5.0).contains(&at), "{at}");
    assert_eq!(status.lost_sources.system_audio, None);
    assert_eq!(
        h.rig.count(|step| *step == Step::PlanChanged),
        1,
        "told once, not at every drain"
    );

    within(h.runtime.stop()).await.unwrap();
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    let details = h.recording_details().await;
    assert!(details.contains("(The microphone stopped 0:0"), "{details}");
}

/// A full disk loses every further second, and once the captions had ended
/// nothing said so before Stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audio_that_cannot_be_saved_is_said_until_saving_works_again() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.fail_on_send = Some(1));
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig
        .until("captions stopped", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    assert_eq!(
        h.runtime.status().await.recording_file,
        RecordingFile::default()
    );
    assert_eq!(h.rig.count(|step| *step == Step::PlanChanged), 0);

    let full = Some(ErrorKind::StorageFull);
    h.rig.edit(|script| script.write_error = full);
    h.drain(3).await;
    h.rig
        .until("the windows to be told", |steps| {
            steps.contains(&Step::PlanChanged)
        })
        .await;
    assert_eq!(
        h.runtime.status().await.recording_file.failing,
        Some(WriteFailure::DiskFull)
    );
    assert_eq!(
        h.rig.count(|step| *step == Step::PlanChanged),
        1,
        "told once, not at every second lost"
    );
    let restored = Step::Window(WindowChange::Restore);
    assert_eq!(
        h.rig.count(|step| *step == restored),
        1,
        "a minimised window can't say it"
    );

    h.rig.edit(|script| script.write_error = None);
    h.drain(1).await;
    h.rig
        .until("the windows to be told again", |steps| {
            steps.iter().filter(|s| **s == Step::PlanChanged).count() == 2
        })
        .await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!(file.failing, None);
    assert!((file.unwritten_seconds - 3.0).abs() < 1e-9, "{file:?}");

    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        duration_seconds,
        unwritten_seconds,
        ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert!((duration_seconds - 4.0).abs() < 1e-9, "{duration_seconds}");
    assert!((unwritten_seconds - 3.0).abs() < 1e-9);
    assert_eq!(
        h.runtime.status().await.recording_file,
        RecordingFile::default()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn status_counts_loss_and_checks_space_through_repeated_write_failures() {
    let h = Harness::new().await;
    h.rig.edit(|s| s.minutes_of_room = Some(12));
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig.edit(|s| {
        s.write_error = Some(ErrorKind::StorageFull);
        s.minutes_of_room = Some(0);
    });
    h.drain(3).await;
    let status = serde_json::to_value(h.runtime.status().await).unwrap();
    assert_eq!(
        status["recordingFile"],
        serde_json::json!({
            "failing": "disk-full", "unwrittenSeconds": 3.0, "minutesLeft": 0
        })
    );

    h.rig.edit(|s| s.minutes_of_room = Some(18));
    h.drain(28).await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!(file.minutes_left, Some(18));
    assert!((file.unwritten_seconds - 31.0).abs() < 1e-9);
    h.rig.edit(|s| {
        s.write_error = Some(ErrorKind::Other);
        s.minutes_of_room = None;
    });
    h.drain(1).await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!(
        (file.failing, file.minutes_left),
        (Some(WriteFailure::Other), None)
    );
    h.rig.edit(|s| {
        s.write_error = None;
        s.minutes_of_room = Some(60);
    });
    h.drain(1).await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!((file.failing, file.minutes_left), (None, None));
    assert!((file.unwritten_seconds - 32.0).abs() < 1e-9);
    h.rig.edit(|s| {
        s.write_error = Some(ErrorKind::StorageFull);
        s.minutes_of_room = Some(1);
    });
    h.drain(2).await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!(
        (file.failing, file.minutes_left),
        (Some(WriteFailure::DiskFull), Some(1))
    );
    assert!((file.unwritten_seconds - 34.0).abs() < 1e-9);
    h.rig.edit(|s| s.write_error = None);
    within(h.runtime.stop()).await.unwrap();
}

/// A device can stop supplying audio before it signals a loss. Until we have
/// samples to write again, an empty drain cannot establish that the disk works.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_drains_do_not_announce_recovery_after_a_failed_write() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig.edit(|s| s.write_error = Some(ErrorKind::StorageFull));
    h.drain(1).await;
    let failed = h.runtime.status().await.recording_file;
    assert_eq!(failed.failing, Some(WriteFailure::DiskFull));
    assert!((failed.unwritten_seconds - 1.0).abs() < 1e-9);

    h.rig.edit(|s| {
        s.mic_per_drain = 0;
        s.system_per_drain = 0;
    });
    h.drain(2).await;
    let status = h.runtime.status().await;
    assert_eq!(status.lost_sources.microphone, None);
    assert_eq!(status.recording_file, failed);

    // Freeing space cannot be confirmed until a nonempty write succeeds.
    h.rig.edit(|s| s.write_error = None);
    h.drain(2).await;
    let status = h.runtime.status().await;
    assert_eq!(status.lost_sources.microphone, None);
    assert_eq!(status.recording_file, failed);
    h.rig.edit(|s| s.mic_per_drain = SECOND);
    h.drain(1).await;
    let recovered = h.runtime.status().await.recording_file;
    assert_eq!(recovered.failing, None);
    assert!((recovered.unwritten_seconds - 1.0).abs() < 1e-9);
    within(h.runtime.stop()).await.unwrap();
}

/// Nothing is lost while nothing is recorded, and then the screens have to say
/// that the microphone is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_disk_is_not_said_while_nothing_is_recorded() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig
        .edit(|script| script.write_error = Some(ErrorKind::StorageFull));
    h.drain(1).await;
    assert_eq!(
        h.runtime.status().await.recording_file.failing,
        Some(WriteFailure::DiskFull)
    );
    h.rig.edit(|script| {
        script.mic_lost = true;
        script.mic_per_drain = 0;
        script.system_per_drain = 0;
    });
    h.drain(2).await;
    let status = h.runtime.status().await;
    // The earlier loss is still part of the total.
    assert_eq!(status.recording_file.failing, None);
    assert!((status.recording_file.unwritten_seconds - 1.0).abs() < 1e-9);
    assert!(status.lost_sources.microphone.is_some());
    h.rig.edit(|script| script.write_error = None);
    within(h.runtime.stop()).await.unwrap();
}

/// Bringing the window back can take the keyboard, so a disk that hovers at
/// full doesn't do it at every change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_that_hovers_at_full_brings_the_window_back_once() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    let full = Some(ErrorKind::StorageFull);
    for (told, error) in (1..).zip([full, None, full]) {
        h.rig.edit(|script| script.write_error = error);
        h.drain(1).await;
        h.rig
            .until("the windows to be told", |steps| {
                steps.iter().filter(|s| **s == Step::PlanChanged).count() == told
            })
            .await;
    }
    let restored = Step::Window(WindowChange::Restore);
    assert_eq!(h.rig.count(|step| *step == restored), 1);
    h.rig.edit(|script| script.write_error = None);
    within(h.runtime.stop()).await.unwrap();
}

/// The disk fills again soon after the window came back, and stays full: the
/// window can't stay away for the rest of the meeting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_that_fills_again_brings_the_window_back_after_the_pause() {
    let rig = Arc::new(Rig::default());
    let (lost, losses) = watch::channel(LostSources::default());
    let (file, files) = watch::channel(RecordingFile::default());
    let telling = tokio::spawn(super::shell::tell_windows(
        Arc::new(FakeShell(Arc::clone(&rig))),
        losses,
        files,
        Duration::from_millis(400),
    ));
    let full = RecordingFile {
        failing: Some(WriteFailure::DiskFull),
        ..RecordingFile::default()
    };
    for (told, state) in (1..).zip([full, RecordingFile::default(), full]) {
        file.send_replace(state);
        rig.until("the windows to be told", |steps| {
            steps.iter().filter(|s| **s == Step::PlanChanged).count() >= told
        })
        .await;
    }
    let restored = Step::Window(WindowChange::Restore);
    rig.until("the window to come back again", |steps| {
        steps.iter().filter(|s| **s == restored).count() == 2
    })
    .await;
    drop((lost, file));
    within(telling).await.unwrap();
}

/// The place in the file, which lacks what could not be written, and not the
/// time since the meeting began.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_microphone_lost_after_a_failed_write_is_placed_where_the_file_has_it() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig
        .edit(|script| script.write_error = Some(ErrorKind::StorageFull));
    h.drain(6).await;
    h.rig.edit(|script| script.write_error = None);
    h.drain(1).await;
    h.rig.edit(|script| {
        script.mic_lost = true;
        script.mic_per_drain = 0;
    });
    h.drain(1).await;
    let status = h.runtime.status().await;
    let at = status.lost_sources.microphone.expect("lost");
    assert!((1.0..=3.0).contains(&at), "{at}");
    within(h.runtime.stop()).await.unwrap();
    let details = h.recording_details().await;
    // The captions ended with the first failed write, and the transcript was
    // then made from a recording that lacks six seconds.
    assert!(details.contains("About 6 seconds"), "{details}");
    assert!(!details.contains("complete audio"), "{details}");
}

/// A failed write ends the captions, and the reason given is the write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn captions_ended_by_a_failed_write_do_not_blame_the_connection() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    let broken = Some(ErrorKind::Other);
    h.rig.edit(|script| script.write_error = broken);
    h.drain(1).await;
    h.rig
        .until("captions stopped", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    let status = h.runtime.status().await;
    assert_eq!(status.recording_file.failing, Some(WriteFailure::Other));
    assert_eq!(
        status.caption_interruption,
        Some(kw_meeting_core::feed::CaptionInterruption::Write)
    );
    let said = status.transcript_failure.unwrap();
    assert!(
        said.starts_with("Some audio could not be written."),
        "{said}"
    );
    assert!(
        !said.contains("connection") && !said.ends_with(".."),
        "{said}"
    );
    within(h.runtime.stop()).await.unwrap();
}

/// While there is still time to free some.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_running_out_is_said_while_recording_and_taken_back() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.minutes_of_room = Some(12));
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig
        .until("the windows to be told", |steps| {
            steps.contains(&Step::PlanChanged)
        })
        .await;
    let file = h.runtime.status().await.recording_file;
    assert_eq!((file.failing, file.minutes_left), (None, Some(12)));
    let restored = Step::Window(WindowChange::Restore);
    assert_eq!(h.rig.count(|step| *step == restored), 0);

    h.rig.edit(|script| script.minutes_of_room = Some(500));
    h.drain(30).await;
    assert_eq!(h.runtime.status().await.recording_file.minutes_left, None);
    within(h.runtime.stop()).await.unwrap();
}

/// Before the microphone opens, and without advice about the microphone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_meeting_does_not_start_on_a_nearly_full_disk() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.minutes_of_room = Some(4));
    let refusal = within(h.start(true)).await.unwrap_err();
    assert_eq!(refusal, recorder::NO_ROOM);
    assert!(!h.rig.steps().contains(&Step::MicOpened));
    assert!(h.files().is_empty(), "{:?}", h.files());
    assert_eq!(h.runtime.state().await, MeetingState::Idle);

    h.rig.edit(|script| script.minutes_of_room = Some(5));
    within(h.start(true)).await.unwrap();
    within(h.runtime.stop()).await.unwrap();
}

/// Record was pressed there, so that window says why nothing is recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_refused_from_an_offer_keeps_the_offer_on_screen() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.minutes_of_room = Some(4));
    let call = Detected::new(
        "zoom",
        "Zoom",
        "Zoom.exe".to_owned(),
        CallSignal::CallProcess,
    );
    let mut held = h.runtime.watch.lock().await;
    held.watcher.consider(&[call], true);
    drop(held);
    let refusal = within(h.start(true)).await.unwrap_err();
    assert_eq!(refusal, recorder::NO_ROOM);
    let steps = h.rig.steps();
    assert!(steps.contains(&Step::Window(WindowChange::Show(Mode::Compact))));
    assert!(!steps.contains(&Step::Window(WindowChange::Hide)));
}

/// The loopback stayed on the output that was the default at Start, so whoever
/// talked after the headphones were connected was missing from the recording.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_default_output_is_recorded_from_where_it_took_over() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(2).await;

    // Headphones are connected a quarter into this second.
    h.rig.edit(|script| {
        script.output = "headphones";
        script.earlier_per_drain = SECOND / 4;
    });
    h.drain(1).await;
    // Somebody talks from the middle of the next one, and goes on.
    h.rig.edit(|script| {
        script.earlier_per_drain = 0;
        script.system_per_drain = SECOND / 2;
    });
    h.drain(1).await;
    h.rig.edit(|script| script.system_per_drain = SECOND);
    h.drain(1).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );

    // Stop drains one second more.
    within(h.runtime.stop()).await.unwrap();
    let (speakers, neither, headphones) = (pcm(0.25 + 0.1), pcm(0.25), pcm(0.25 + 0.2));
    assert_eq!(
        h.runs(),
        [
            (speakers, 2 * SECOND + SECOND / 4),
            (neither, SECOND + SECOND / 4),
            (headphones, 2 * SECOND + SECOND / 2),
        ]
    );
    assert_eq!(h.rig.count(|step| *step == Step::SystemOpened), 2);
    assert_eq!(h.rig.count(|step| *step == Step::SystemReleased), 2);
    assert_eq!(h.rig.count(|step| *step == Step::PlanChanged), 0);
}

/// KNEG-752: a call on an output that isn't recorded looks like this, and so do
/// people who listen. The screens say it without calling it a fault.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn others_who_are_not_heard_for_two_minutes_are_named_until_they_are() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(3).await;
    h.rig.edit(|script| script.system_per_drain = 0);
    h.drain(119).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    h.drain(1).await;
    let lost = h.runtime.status().await.lost_sources;
    assert_eq!(lost.others_unheard, Some(3.0), "when they were last heard");
    assert_eq!(lost.system_audio, None, "no fault");
    h.rig.edit(|script| script.system_per_drain = SECOND);
    h.drain(1).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    within(h.runtime.stop()).await.unwrap();
}

/// While the default output isn't recorded, its silence says nothing about the
/// others. The two minutes start when it is recorded again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_output_that_was_lost_is_not_called_silent_when_it_comes_back() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig.edit(|script| {
        script.system_per_drain = 0;
        script.output = "headphones";
        script.system_error = Some("in use by another program");
    });
    h.drain(125).await;
    let lost = h.runtime.status().await.lost_sources;
    assert_eq!(lost.system_audio, Some(2.0));
    assert_eq!(lost.others_unheard, None, "the loss is what is said");

    h.rig.edit(|script| script.system_error = None);
    h.drain(10).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    h.drain(120).await;
    let lost = h.runtime.status().await.lost_sources;
    assert_eq!(lost.others_unheard, Some(2.0), "still quiet two minutes on");
    within(h.runtime.stop()).await.unwrap();
}

/// Nobody was to be recorded but the microphone's own user.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nobody_is_unheard_in_a_meeting_without_system_audio() {
    let h = Harness::new().await;
    within(h.start(false)).await.unwrap();
    h.drain(121).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    within(h.runtime.stop()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_output_that_cannot_be_opened_is_said_until_it_is_recorded() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig.edit(|script| {
        script.output = "headphones";
        script.system_error = Some("in use by another program");
    });
    h.drain(4).await;
    let status = h.runtime.status().await;
    assert_eq!(status.state, MeetingState::Recording, "the rest goes on");
    assert_eq!(status.lost_sources.microphone, None);
    // Missing after the second drain, said from the sixth on.
    assert_eq!(status.lost_sources.system_audio, Some(2.0));
    let told = |steps: &[Step]| {
        steps
            .iter()
            .filter(|step| matches!(step, Step::PlanChanged))
            .count()
    };
    h.rig
        .until("the windows to be told", |steps| told(steps) == 1)
        .await;

    // Opened after the first of these three, heard from the second on.
    h.rig.edit(|script| script.system_error = None);
    h.drain(3).await;
    assert_eq!(
        h.runtime.status().await.lost_sources,
        LostSources::default()
    );
    h.rig
        .until("the windows to be told again", |steps| told(steps) == 2)
        .await;

    within(h.runtime.stop()).await.unwrap();
    assert_eq!(
        h.runs(),
        [
            (pcm(0.25 + 0.1), 2 * SECOND),
            (pcm(0.25), 5 * SECOND),
            (pcm(0.25 + 0.2), 3 * SECOND),
        ]
    );
    let details = h.recording_details().await;
    let gap = "sound output could not be recorded from about 0:02 to 0:07.";
    assert!(details.contains(gap), "{details}");
}

/// While nothing can be written the place in the file stands still, however much
/// each drain brings.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_output_missing_while_the_disk_is_full_is_placed_where_the_file_stands() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig.edit(|script| {
        script.write_error = Some(ErrorKind::StorageFull);
        script.mic_per_drain = 4 * SECOND;
        script.system_per_drain = 4 * SECOND;
    });
    h.drain(1).await;
    h.rig.edit(|script| {
        script.mic_per_drain = SECOND;
        script.system_per_drain = SECOND;
        script.output = "headphones";
        script.system_error = Some("in use by another program");
    });
    h.drain(4).await;
    h.rig.edit(|script| script.system_error = None);
    h.drain(3).await;
    h.rig.edit(|script| script.write_error = None);
    within(h.runtime.stop()).await.unwrap();
    let details = h.recording_details().await;
    let gap = "sound output could not be recorded at about 0:02.";
    assert!(details.contains(gap), "{details}");
}

/// The default can move to a docked screen while the call stays on the output
/// that was chosen in the call app.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sound_that_stays_on_the_first_output_is_still_recorded() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig.edit(|script| {
        script.output = "screen";
        script.system_per_drain = 0;
        script.earlier_per_drain = SECOND;
    });
    h.drain(3).await;
    within(h.runtime.stop()).await.unwrap();
    assert_eq!(h.rig.count(|step| *step == Step::SystemOpened), 2);
    assert_eq!(h.runs(), [(pcm(0.25 + 0.1), 6 * SECOND)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quit_before_stop_and_overlapping_recovery_never_duplicate_audio_or_text() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.type_notes("Fictional travel plan").await;
    h.drain(2).await;
    h.rig.gates.flush.hold();
    let runtime = h.runtime.clone();
    let exiting = tokio::spawn(async move { runtime.end_for_exit().await });
    h.rig.gates.flush.arrivals(1).await;
    assert!(within(h.runtime.stop()).await.is_err());
    h.rig.gates.flush.release();
    within(exiting).await.unwrap();
    assert_eq!(h.rig.count(|step| *step == Step::Finish), 1);
    let key = h.recording();
    h.db.close().await;
    let reopen = || async {
        let db = Db::open(&h.dir.path().join("knegiswhisper.db"))
            .await
            .unwrap();
        Harness::over(h.dir.clone(), db)
    };
    let first = reopen().await;
    let other = reopen().await;
    first.rig.gates.whole.hold();
    let runtime = first.runtime.clone();
    let request = key.clone();
    let recovering = tokio::spawn(async move { runtime.recover_recording(&request).await });
    first.rig.gates.whole.arrivals(1).await;
    assert!(within(first.runtime.recover_recording(&key)).await.is_err());
    assert!(within(other.runtime.recover_recording(&key)).await.is_err());
    assert!(other.rows().await.is_empty());
    first.rig.gates.whole.release();
    let outcome = within(recovering).await.unwrap().unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_attached: true,
        ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert!(within(other.runtime.recover_recording(&key)).await.is_err());
    assert_eq!(other.rig.count(|step| *step == Step::WholePass), 0);
    first.db.close().await;
    other.db.close().await;
    let after = reopen().await;
    let rows = after.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, note_id);
    assert_eq!(rows[0].1, "Fictional travel plan");
    assert_eq!(after.recording(), key);
    assert!(after
        .runtime
        .recoverable_recordings()
        .await
        .unwrap()
        .is_empty());
    after.db.close().await;
}

/// The longest any one wait may take before the test fails rather than hangs.
const LIMIT: Duration = Duration::from_secs(30);

/// One second of audio at the recorder's rate, which is what each scripted
/// capture delivers per drain unless a test says otherwise.
const SECOND: usize = 16_000;

/// The computer's default output, unless a test moves it.
const SPEAKERS: &str = "speakers";

/// Bytes the recorder allocates for one drain's two blocks of `f32` samples,
/// at one second from each capture.
const DRAIN_BYTES: usize = 2 * SECOND * std::mem::size_of::<f32>();

/* ------------------------------------------------------------------- gates */

#[derive(Debug, Default)]
struct GateState {
    held: bool,
    arrived: usize,
    abandoned: bool,
}

/// A point where a fake waits for the test.
///
/// Open unless a test holds it. Held, it lets nothing through until
/// [`Gate::release`]. Usable from the
/// recorder's plain thread ([`Gate::pass`]) and from tasks
/// ([`Gate::pass_async`]); a test waits for arrivals with [`Gate::arrivals`].
#[derive(Debug, Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
    notify: Notify,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        self.changed.notify_all();
        self.notify.notify_waiters();
    }

    fn set(&self, change: impl FnOnce(&mut GateState)) {
        change(&mut self.lock());
        self.wake();
    }

    fn hold(&self) {
        self.set(|state| state.held = true);
    }

    fn release(&self) {
        self.set(|state| state.held = false);
    }

    fn abandon(&self) {
        self.set(|state| state.abandoned = true);
    }

    const fn through(state: &GateState) -> bool {
        !state.held || state.abandoned
    }

    /// Arrive, then wait to be let through, on a plain thread.
    fn pass(&self) {
        let mut state = self.lock();
        state.arrived += 1;
        self.wake();
        while !Self::through(&state) {
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Arrive, then wait to be let through, in a task.
    async fn pass_async(&self) {
        self.set(|state| state.arrived += 1);
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if Self::through(&self.lock()) {
                return;
            }
            notified.await;
        }
    }

    /// For a test: wait until `n` have arrived in all.
    async fn arrivals(&self, n: usize) {
        within(async {
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.lock().arrived >= n {
                    return;
                }
                notified.await;
            }
        })
        .await;
    }

    /// [`Self::arrivals`], from a plain thread.
    fn arrivals_blocking(&self, n: usize) {
        let deadline = Instant::now() + LIMIT;
        let mut state = self.lock();
        while state.arrived < n {
            assert!(Instant::now() < deadline, "nothing arrived at the gate");
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Every gate, by what it stands in front of.
#[derive(Debug, Default)]
struct Gates {
    // The recorder thread.
    mic_open: Gate,
    mic_start: Gate,
    system_open: Gate,
    system_start: Gate,
    /// Before the thread says it started.
    ready: Gate,
    /// Finish or Cancel, as the thread takes it.
    command: Gate,
    /// Before Cancel deletes the recording.
    discard: Gate,
    /// Before the thread answers Finish or Cancel.
    reply: Gate,
    /// Each capture, as the thread lets it go.
    release: Gate,
    // The provider.
    connect: Gate,
    send: Gate,
    resume: Gate,
    finish: Gate,
    cancel: Gate,
    // The meeting window.
    flush: Gate,
    // The whole-recording pass.
    whole: Gate,
}

impl Gates {
    fn all(&self) -> [&Gate; 16] {
        [
            &self.mic_open,
            &self.mic_start,
            &self.system_open,
            &self.system_start,
            &self.ready,
            &self.command,
            &self.discard,
            &self.reply,
            &self.release,
            &self.connect,
            &self.send,
            &self.resume,
            &self.finish,
            &self.cancel,
            &self.flush,
            &self.whole,
        ]
    }
}

/* ------------------------------------------------------------------- trace */

/// One thing a fake did or was asked to do, in the order it happened.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    // The recorder thread.
    MicOpened,
    MicStarted,
    SystemOpened,
    SystemStarted,
    Ready,
    /// The nth drain was written to the recording and forwarded.
    Drained(usize),
    Finish,
    Cancel,
    Discarding,
    Replied,
    MicReleased,
    SystemReleased,
    // The provider.
    Built,
    Connect,
    Resumes(AudioSource, u64),
    Sending(AudioSource),
    Sent(AudioSource),
    Pulse(usize),
    Accepted(&'static str),
    ProviderFinish,
    ProviderCancel,
    // The shell.
    State(MeetingState),
    Window(WindowChange),
    Transcript(String),
    Outcome(serde_json::Value),
    Progress(Option<Stage>),
    PlanChanged,
    Language(Option<String>),
    FinalLanguages(Vec<kw_meeting_core::language::Change>),
    FinalHint(String, Option<String>),
    NoteCompleted(i64),
    Meters {
        system: bool,
    },
    Offer(bool),
    PlacementRemembered,
    FlushAsked,
    IndicatorLost,
    // The whole-recording pass.
    WholePass,
    WholePassDone,
}

/// What a fake's script says, read at the moment it acts.
#[derive(Debug, Clone)]
struct Script {
    provider: &'static str,
    /// The microphone fails to open, with these words.
    indicator_missing: bool,
    mic_error: Option<&'static str>,
    mic_per_drain: usize,
    mic_level: f32,
    /// The microphone's stream has ended.
    mic_lost: bool,
    /// What the default output delivers per drain, once captured.
    system_per_drain: usize,
    /// Every write to the recording fails this way.
    write_error: Option<ErrorKind>,
    /// Minutes of recording the disk has room for, when it says.
    minutes_of_room: Option<u64>,
    /// The computer's default output.
    output: &'static str,
    /// What an output delivers per drain once it is no longer the default.
    earlier_per_drain: usize,
    /// System audio fails to open, with these words.
    system_error: Option<&'static str>,
    /// The provider accepts these words as a final after its nth send
    /// (counted from 1, across both captures).
    finals: Vec<(usize, &'static str)>,
    /// The provider's nth send fails, as a provider fault.
    fail_on_send: Option<usize>,
    live_switch: bool,
    rotate_clock: bool,
    lose_finish_reply: bool,
    fail_during_capture: bool,
    whole: Whole,
    /// What the meeting window answers when exit asks for its notes.
    flush: Result<(), String>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            provider: "local",
            indicator_missing: false,
            mic_error: None,
            mic_per_drain: SECOND,
            mic_level: 0.25,
            mic_lost: false,
            system_per_drain: SECOND,
            write_error: None,
            minutes_of_room: None,
            output: SPEAKERS,
            earlier_per_drain: 0,
            system_error: None,
            finals: Vec::new(),
            fail_on_send: None,
            live_switch: false,
            rotate_clock: false,
            lose_finish_reply: false,
            fail_during_capture: false,
            whole: Whole::Text("the whole recording, transcribed"),
            flush: Ok(()),
        }
    }
}

/// What the whole-recording pass answers.
#[derive(Debug, Clone)]
enum Whole {
    Text(&'static str),
    Fails(&'static str),
}

/// Gates, trace, script and drain ticks, shared by every fake of one runtime.
#[derive(Debug, Default)]
struct Rig {
    #[cfg(all(windows, feature = "tauri-test", debug_assertions))]
    native_panel: std::sync::OnceLock<tauri::AppHandle>,
    /// Every fake provider holds a lease on this, as local streaming does.
    stream: std::sync::OnceLock<Arc<crate::sherpa_stream::SherpaStream>>,
    gates: Gates,
    trace: Mutex<Vec<Step>>,
    traced: Notify,
    ticks: Mutex<usize>,
    ticked: Condvar,
    abandoned: AtomicBool,
    script: Mutex<Script>,
    feed: Mutex<Option<kw_meeting_core::feed::Stats>>,
}

impl Rig {
    fn note(&self, step: Step) {
        self.trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(step);
        self.traced.notify_waiters();
    }

    fn steps(&self) -> Vec<Step> {
        self.trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn count(&self, matches: impl Fn(&Step) -> bool) -> usize {
        self.steps().iter().filter(|step| matches(step)).count()
    }

    /// Where `step` first happened.
    fn first(&self, step: &Step) -> usize {
        self.steps()
            .iter()
            .position(|seen| seen == step)
            .unwrap_or_else(|| panic!("{step:?} never happened: {:#?}", self.steps()))
    }

    /// Wait until the trace satisfies `done`.
    async fn until(&self, what: &str, done: impl Fn(&[Step]) -> bool) {
        let waited = tokio::time::timeout(LIMIT, async {
            loop {
                let notified = self.traced.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if done(&self.steps()) {
                    return;
                }
                notified.await;
            }
        })
        .await;
        assert!(waited.is_ok(), "never saw {what}: {:#?}", self.steps());
    }

    fn script(&self) -> Script {
        self.script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn edit(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn tick(&self, n: usize) {
        *self.ticks.lock().unwrap_or_else(PoisonError::into_inner) += n;
        self.ticked.notify_all();
    }

    /// Take one drain tick, waiting up to `wait` for one.
    fn take_tick(&self, wait: Duration) -> bool {
        let mut ticks = self.ticks.lock().unwrap_or_else(PoisonError::into_inner);
        if *ticks == 0 {
            ticks = self
                .ticked
                .wait_timeout(ticks, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if *ticks > 0 {
            *ticks -= 1;
            true
        } else {
            false
        }
    }

    /// Let everything go: the test is over, however it ended.
    fn abandon(&self) {
        self.abandoned.store(true, Ordering::SeqCst);
        for gate in self.gates.all() {
            gate.abandon();
        }
        self.ticked.notify_all();
    }
}

/// Fail rather than hang.
async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, work)
        .await
        .expect("the harness waited longer than its limit")
}

/* ---------------------------------------------------------------- recorder */

/// Captures the test controls, behind the recorder thread's own loop.
struct FakeDevices {
    rig: Arc<Rig>,
    /// A drain tick was handed out and its drain has not been noted yet.
    draining: bool,
}

/// One scripted capture: a block of constant level per drain.
struct FakeCapture {
    rig: Arc<Rig>,
    source: AudioSource,
    /// The output it records; empty for the microphone.
    output: &'static str,
    meter: LevelMeter,
}

impl Source for FakeCapture {
    fn play(&self) -> Result<(), String> {
        match self.source {
            AudioSource::Mic => {
                self.rig.gates.mic_start.pass();
                self.rig.note(Step::MicStarted);
            }
            AudioSource::System => {
                self.rig.gates.system_start.pass();
                self.rig.note(Step::SystemStarted);
            }
        }
        Ok(())
    }

    fn drain(&self) -> Track {
        let script = self.rig.script();
        let (samples, level) = match self.source {
            AudioSource::Mic => (script.mic_per_drain, script.mic_level),
            AudioSource::System => {
                let samples = if self.output == script.output {
                    script.system_per_drain
                } else {
                    script.earlier_per_drain
                };
                let level = if self.output == SPEAKERS { 0.1 } else { 0.2 };
                (samples, level)
            }
        };
        Track::mono(vec![level; samples])
    }

    fn lost(&self) -> bool {
        self.source == AudioSource::Mic && self.rig.script().mic_lost
    }

    fn level(&self) -> LevelReader {
        self.meter.reader()
    }

    fn device_name(&self) -> Option<&str> {
        matches!(self.source, AudioSource::Mic).then_some("Harness microphone")
    }

    fn on_default_output(&self, _role: OutputRole) -> bool {
        self.output == self.rig.script().output
    }

    fn same_output(&self, other: &Self) -> bool {
        self.output == other.output
    }
}

impl Drop for FakeCapture {
    fn drop(&mut self) {
        self.rig.gates.release.pass();
        self.rig.note(match self.source {
            AudioSource::Mic => Step::MicReleased,
            AudioSource::System => Step::SystemReleased,
        });
    }
}

impl Devices for FakeDevices {
    type Microphone = FakeCapture;
    type System = FakeCapture;

    fn microphone(
        &mut self,
        _name: Option<&str>,
        _permit: kw_audio_core::CapturePermit,
    ) -> Result<FakeCapture, String> {
        self.rig.gates.mic_open.pass();
        self.rig.note(Step::MicOpened);
        if let Some(error) = self.rig.script().mic_error {
            return Err(error.to_owned());
        }
        Ok(FakeCapture {
            rig: Arc::clone(&self.rig),
            source: AudioSource::Mic,
            output: "",
            meter: LevelMeter::new(),
        })
    }

    fn system(
        &mut self,
        _role: OutputRole,
        _permit: kw_audio_core::CapturePermit,
        meter: LevelMeter,
    ) -> Result<FakeCapture, String> {
        self.rig.gates.system_open.pass();
        self.rig.note(Step::SystemOpened);
        let script = self.rig.script();
        if let Some(error) = script.system_error {
            return Err(error.to_owned());
        }
        Ok(FakeCapture {
            rig: Arc::clone(&self.rig),
            source: AudioSource::System,
            output: script.output,
            meter,
        })
    }

    /// No output of this harness ever ends.
    fn system_again(
        &mut self,
        ended: &FakeCapture,
        _permit: kw_audio_core::CapturePermit,
        _meter: LevelMeter,
    ) -> Result<FakeCapture, String> {
        Err(format!("{} never ended", ended.output))
    }

    /// Nor does one open late.
    fn late(&mut self) -> Vec<FakeCapture> {
        Vec::new()
    }

    fn next(
        &mut self,
        commands: &sync_mpsc::Receiver<RecorderCommand>,
    ) -> Result<RecorderCommand, sync_mpsc::RecvTimeoutError> {
        // Back here means the last drain was written and forwarded.
        if std::mem::take(&mut self.draining) {
            let n = self.rig.count(|step| matches!(step, Step::Drained(_))) + 1;
            self.rig.note(Step::Drained(n));
        }
        loop {
            if self.rig.abandoned.load(Ordering::SeqCst) {
                // As if the session had been dropped: the thread closes the
                // file and leaves.
                return Err(sync_mpsc::RecvTimeoutError::Disconnected);
            }
            match commands.try_recv() {
                Ok(command) => {
                    self.rig.note(match &command {
                        RecorderCommand::Finish { .. } => Step::Finish,
                        RecorderCommand::Cancel { .. } => Step::Cancel,
                    });
                    self.rig.gates.command.pass();
                    return Ok(command);
                }
                Err(sync_mpsc::TryRecvError::Disconnected) => {
                    return Err(sync_mpsc::RecvTimeoutError::Disconnected)
                }
                Err(sync_mpsc::TryRecvError::Empty) => {}
            }
            if self.rig.take_tick(Duration::from_millis(2)) {
                assert!(
                    !self.rig.script().fail_during_capture,
                    "synthetic recorder failure"
                );
                self.draining = true;
                return Err(sync_mpsc::RecvTimeoutError::Timeout);
            }
        }
    }

    fn write(&mut self, file: &mut std::fs::File, pcm: &[u8]) -> std::io::Result<()> {
        match self.rig.script().write_error {
            Some(kind) => Err(kind.into()),
            None => std::io::Write::write_all(file, pcm),
        }
    }

    fn minutes_of_room(&mut self, _directory: &Path) -> Option<u64> {
        self.rig.script().minutes_of_room
    }

    fn before_ready(&mut self) {
        self.rig.gates.ready.pass();
        self.rig.note(Step::Ready);
    }

    fn before_discard(&mut self) {
        self.rig.gates.discard.pass();
        self.rig.note(Step::Discarding);
    }

    fn before_reply(&mut self) {
        self.rig.gates.reply.pass();
        if self.rig.script().lose_finish_reply {
            panic!("synthetic fault closing the recorder");
        }
        self.rig.note(Step::Replied);
    }
}

struct FakeRecorder(Arc<Rig>);

impl OpenRecorder for FakeRecorder {
    fn open(
        &self,
        path: PathBuf,
        system: bool,
        microphone: Option<String>,
        permit: kw_audio_core::CapturePermit,
        resumable: bool,
    ) -> Result<PendingRecorder, String> {
        let pending = recorder::spawn_recorder_with(
            FakeDevices {
                rig: Arc::clone(&self.0),
                draining: false,
            },
            path,
            system,
            microphone,
            permit,
            resumable,
        )?;
        *self.0.feed.lock().unwrap() = Some(pending.stats());
        Ok(pending)
    }
}

/* ---------------------------------------------------------------- provider */

/// A provider that answers as its script says, once its gates let it.
struct FakeProvider {
    rig: Arc<Rig>,
    events: kw_meeting_core::live::Sender,
    capabilities: &'static MeetingProviderCapabilities,
    sends: usize,
    rotation: Option<(Instant, kw_meeting_core::openai::SessionClock)>,
    /// What it accepted, which is what `finish` hands back.
    accepted: Vec<TranscriptEvent>,
}

#[async_trait::async_trait]
impl MeetingTranscriptionProvider for FakeProvider {
    async fn connect(&mut self, _config: MeetingProviderConfig) -> Result<(), MeetingError> {
        if self.rig.script().rotate_clock {
            let start = Instant::now();
            let limit = kw_meeting_core::capabilities("openai-realtime")
                .unwrap()
                .session_limit;
            self.rotation = Some((
                start,
                kw_meeting_core::openai::SessionClock::new(limit, start),
            ));
        }
        self.rig.note(Step::Connect);
        self.rig.gates.connect.pass_async().await;
        Ok(())
    }

    async fn send_audio(&mut self, chunk: AudioChunk) -> Result<(), MeetingError> {
        self.sends += 1;
        let sent = self.sends;
        if let Some((start, clock)) = &mut self.rotation {
            // The sustained fixture submits one second on each of two inputs.
            let now = *start + Duration::from_secs(u64::try_from((sent - 1) / 2).unwrap());
            if clock.should_reconnect(now) {
                clock.reconnected(now);
            }
        }
        self.rig.note(Step::Sending(chunk.source));
        self.rig.gates.send.pass_async().await;
        if chunk.source == AudioSource::Mic
            && chunk.pcm.first_chunk().copied() == Some((-16383_i16).to_le_bytes())
        {
            self.rig.note(Step::Pulse(sent));
        }
        self.rig.note(Step::Sent(chunk.source));
        let script = self.rig.script();
        if script.fail_on_send == Some(sent) {
            return Err(MeetingError::ProviderFault {
                provider: "harness".to_owned(),
                detail: "the scripted provider failed".to_owned(),
            });
        }
        for (_, words) in script.finals.iter().filter(|(after, _)| *after == sent) {
            #[allow(clippy::cast_precision_loss)]
            let event = TranscriptEvent {
                text: (*words).to_owned(),
                is_final: true,
                timestamp: sent as f64,
                speaker: None,
                source: chunk.source,
            };
            self.accepted.push(event.clone());
            self.rig.note(Step::Accepted(words));
            let _ = self.events.send(event);
        }
        Ok(())
    }

    async fn switch_language(&mut self, language: Option<String>) -> Result<(), MeetingError> {
        if self.rig.script().live_switch {
            self.rig.note(Step::Language(language));
            Ok(())
        } else {
            Err(MeetingError::ProviderFault {
                provider: "harness".into(),
                detail: "language change refused".into(),
            })
        }
    }

    async fn source_resumes(
        &mut self,
        source: AudioSource,
        at_seconds: f64,
    ) -> Result<(), MeetingError> {
        self.rig.note(Step::Resumes(source, at_seconds.to_bits()));
        self.rig.gates.resume.pass_async().await;
        Ok(())
    }

    async fn pause(&mut self) -> Result<(), MeetingError> {
        Ok(())
    }

    async fn resume(&mut self) -> Result<(), MeetingError> {
        Ok(())
    }

    async fn finish(&mut self) -> Result<MeetingTranscript, MeetingError> {
        self.rig.note(Step::ProviderFinish);
        self.rig.gates.finish.pass_async().await;
        Ok(MeetingTranscript {
            events: self.accepted.clone(),
            reconnects: self
                .rotation
                .as_ref()
                .map_or(0, |(_, clock)| clock.reconnects()),
            ..MeetingTranscript::default()
        })
    }

    fn take_retained(&mut self) -> MeetingTranscript {
        MeetingTranscript {
            events: std::mem::take(&mut self.accepted),
            ..Default::default()
        }
    }

    async fn cancel(&mut self) -> Result<(), MeetingError> {
        self.rig.note(Step::ProviderCancel);
        self.rig.gates.cancel.pass_async().await;
        Ok(())
    }

    fn capabilities(&self) -> &'static MeetingProviderCapabilities {
        self.capabilities
    }
}

struct FakeProviders(Arc<Rig>);

#[async_trait::async_trait]
impl BuildProvider for FakeProviders {
    async fn build(
        &self,
        client: Client,
        events: kw_meeting_core::live::Sender,
    ) -> Result<ProviderBuild, String> {
        let id = self.0.script().provider;
        assert_eq!(kw_meeting_core::client(id), Some(client));
        self.0.note(Step::Built);
        let stream = self.0.stream.get().unwrap();
        Ok(ProviderBuild {
            stream_lease: Some(stream.lease_without_server().await),
            ..ProviderBuild::without_stream_lease(Box::new(FakeProvider {
                rig: Arc::clone(&self.0),
                events,
                capabilities: kw_meeting_core::capabilities(id).unwrap(),
                sends: 0,
                rotation: None,
                accepted: Vec::new(),
            }))
        })
    }
}

/* -------------------------------------------------- whole pass, and shell */

struct FakeWholePass(Arc<Rig>);

#[async_trait::async_trait]
impl TranscribeWhole for FakeWholePass {
    async fn transcribe(
        &self,
        _path: &Path,
        chosen_model: Option<&str>,
        changes: &[kw_meeting_core::language::Change],
    ) -> Result<Option<WholePass>, String> {
        if changes.len() > 1 {
            self.0.note(Step::FinalLanguages(changes.to_vec()));
        } else if let Some(change) = changes.first().filter(|change| !change.language.is_empty()) {
            self.0.note(Step::FinalHint(
                change.language.clone(),
                chosen_model.map(str::to_owned),
            ));
        }
        self.0.note(Step::WholePass);
        self.0.gates.whole.pass_async().await;
        let answer = match self.0.script().whole {
            Whole::Text(text) => Ok(Some(WholePass {
                text: text.to_owned(),
                timings: Vec::new(),
                timing_mismatch: false,
            })),
            Whole::Fails(reason) => Err(reason.to_owned()),
        };
        self.0.note(Step::WholePassDone);
        answer
    }
}

#[derive(Debug)]
struct FakeShell(Arc<Rig>);

#[async_trait::async_trait]
impl MeetingShell for FakeShell {
    async fn indicate(&self, _session: &str, _restore: bool) -> Result<(), String> {
        #[cfg(all(windows, feature = "tauri-test", debug_assertions))]
        if let Some(app) = self.0.native_panel.get() {
            return super::indicator::verify(app, _session, _restore).await;
        }
        if self.0.script().indicator_missing {
            return Err("Missing indicator".into());
        }
        Ok(())
    }

    async fn handoff(&self, _session: &str) {}

    fn indicator_lost(&self, slept: bool) {
        assert!(!slept, "no test lets the computer sleep");
        self.0.note(Step::IndicatorLost);
    }
    fn state(&self, state: MeetingState) {
        #[cfg(all(windows, feature = "tauri-test", debug_assertions))]
        if let Some(app) = self.0.native_panel.get() {
            super::indicator::set_state(app, state);
        }
        self.0.note(Step::State(state));
    }

    fn transcript(&self, event: &TranscriptEvent) {
        self.0.note(Step::Transcript(event.text.clone()));
    }

    fn outcome(&self, outcome: &MeetingOutcome) {
        self.0
            .note(Step::Outcome(serde_json::to_value(outcome).unwrap()));
    }

    fn offer(&self, offer: Option<&Offer>) -> Result<(), String> {
        self.0.note(Step::Offer(offer.is_some()));
        Ok(())
    }

    fn progress(&self, update: FinalisationUpdate) {
        self.0.note(Step::Progress(
            update.progress.map(|progress| progress.stage),
        ));
    }

    fn plan_changed(&self) {
        self.0.note(Step::PlanChanged);
    }

    fn note_completed(&self, note_id: i64) {
        self.0.note(Step::NoteCompleted(note_id));
    }

    fn window(&self, change: WindowChange) {
        self.0.note(Step::Window(change));
    }

    async fn remember_panel_placement(&self) {
        self.0.note(Step::PlacementRemembered);
    }

    fn meters(&self, levels: Levels) {
        self.0.note(Step::Meters {
            system: levels.system.is_some(),
        });
    }

    async fn flush_typed_notes(&self, _within: Duration) -> Result<(), String> {
        self.0.note(Step::FlushAsked);
        self.0.gates.flush.pass_async().await;
        self.0.script().flush
    }

    fn window_report(&self) -> WindowReport {
        WindowReport::default()
    }
}

/* ----------------------------------------------------------------- harness */

/// One runtime, its fakes, a real database file and a recordings directory,
/// all in a temporary directory that no other test shares.
struct Harness {
    rig: Arc<Rig>,
    runtime: Arc<MeetingRuntime>,
    db: Db,
    root: PathBuf,
    notes: Arc<draft::NotesDraft>,
    dir: Arc<tempfile::TempDir>,
}

impl Harness {
    async fn new() -> Self {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let db = Db::open(&dir.path().join("knegiswhisper.db"))
            .await
            .unwrap();
        Self::over(dir, db)
    }

    /// Another runtime over the same database and directory: the
    /// application started again.
    fn restarted(&self) -> Self {
        Self::over(Arc::clone(&self.dir), self.db.clone())
    }

    fn over(dir: Arc<tempfile::TempDir>, db: Db) -> Self {
        let rig = Arc::new(Rig::default());
        let root = dir.path().join("meetings");
        std::fs::create_dir_all(&root).unwrap();
        let policy = kw_network_policy::NetworkPolicy::new().unwrap();
        let local = Arc::new(
            crate::local_model::LocalTranscription::in_directory(
                policy.clone(),
                &dir.path().join("local"),
            )
            .unwrap(),
        );
        let notes = Arc::new(draft::NotesDraft::default());
        let stream = Arc::new(crate::sherpa_stream::SherpaStream::new().unwrap());
        rig.stream.set(Arc::clone(&stream)).unwrap();
        let seams = Seams {
            incidents: Default::default(),
            recording_root: Some(root.clone()),
            recorder: Some(Arc::new(FakeRecorder(Arc::clone(&rig)))),
            provider: Some(Arc::new(FakeProviders(Arc::clone(&rig)))),
            whole_pass: Some(Arc::new(FakeWholePass(Arc::clone(&rig)))),
        };
        let runtime = Arc::new(MeetingRuntime::assemble(
            Arc::new(FakeShell(Arc::clone(&rig))),
            seams,
            db.clone(),
            policy,
            Arc::new(kw_security::MemoryCredentialStore::default()),
            local.shared(),
            crate::local_model::meeting_revive_handle(&local, &db),
            crate::local_model::MeetingServer::new(&local, &db),
            Arc::new(std::sync::RwLock::new(None)),
            stream,
            Arc::clone(&notes),
        ));
        Self {
            rig,
            runtime,
            db,
            root,
            notes,
            dir,
        }
    }

    /// A runtime whose final transcript is made by the real code, with
    /// `revive` in place of starting a model server.
    fn with_local_engine(&self, revive: Arc<dyn crate::local_model::Revive>) -> MeetingRuntime {
        let policy = kw_network_policy::NetworkPolicy::new().unwrap();
        let local = Arc::new(
            crate::local_model::LocalTranscription::in_directory(
                policy.clone(),
                &self.dir.path().join("local"),
            )
            .unwrap(),
        );
        MeetingRuntime::assemble(
            Arc::new(FakeShell(Arc::clone(&self.rig))),
            Seams {
                recording_root: Some(self.root.clone()),
                ..Seams::default()
            },
            self.db.clone(),
            policy,
            Arc::new(kw_security::MemoryCredentialStore::default()),
            local.shared(),
            revive,
            crate::local_model::MeetingServer::new(&local, &self.db),
            Arc::new(std::sync::RwLock::new(None)),
            Arc::new(crate::sherpa_stream::SherpaStream::new().unwrap()),
            Arc::clone(&self.notes),
        )
    }

    async fn start(&self, system_audio: bool) -> Result<Sources, String> {
        self.runtime
            .start_authorized(
                self.rig.script().provider,
                system_audio,
                MeetingPlan::default(),
                CalendarLinkChoice::default(),
                None,
                None,
            )
            .await
    }

    /// Let the recorder drain `n` more times, and wait until it has written
    /// and forwarded each.
    async fn drain(&self, n: usize) {
        let drained = |steps: &[Step]| {
            steps
                .iter()
                .filter(|step| matches!(step, Step::Drained(_)))
                .count()
        };
        let target = drained(&self.rig.steps()) + n;
        self.rig.tick(n);
        self.rig
            .until("the drains", |steps| drained(steps) >= target)
            .await;
    }

    /// As the meeting panel types: into the draft, and so beside the WAV.
    async fn type_notes(&self, text: &str) {
        self.notes.update(text.to_owned()).await.unwrap();
    }

    /// Every note, Trash included: `(id, content, transcript, in Trash)`.
    async fn rows(&self) -> Vec<(i64, String, Option<String>, bool)> {
        sqlx::query_as::<_, (i64, String, Option<String>, Option<String>)>(
            "SELECT id, content, transcript, trashed_at FROM notes ORDER BY id",
        )
        .fetch_all(self.db.pool())
        .await
        .unwrap()
        .into_iter()
        .map(|(id, content, transcript, trashed)| (id, content, transcript, trashed.is_some()))
        .collect()
    }

    /// What the one note says about its recording.
    async fn recording_details(&self) -> String {
        sqlx::query_scalar("SELECT recording_details FROM notes")
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }

    /// What is in the recordings directory, by name.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The one recording's storage key.
    fn recording(&self) -> String {
        let wavs: Vec<String> = self
            .files()
            .into_iter()
            .filter(|name| name.ends_with(".wav"))
            .collect();
        assert_eq!(wavs.len(), 1, "{:?}", self.files());
        wavs[0].clone()
    }

    /// The recording, as how long each level lasts.
    fn runs(&self) -> Vec<(i16, usize)> {
        let reader = hound::WavReader::open(self.root.join(self.recording())).unwrap();
        let samples: Vec<i16> = reader.into_samples::<i16>().map(Result::unwrap).collect();
        samples
            .chunk_by(|a, b| a == b)
            .map(|run| (run[0], run.len()))
            .collect()
    }

    fn stats(&self) -> kw_meeting_core::feed::Stats {
        self.rig.feed.lock().unwrap().as_ref().unwrap().clone()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.rig.abandon();
    }
}

/// `level` as the recording holds it.
fn pcm(level: f32) -> i16 {
    let bytes = kw_audio_core::wav::encode_pcm(&[level]);
    i16::from_le_bytes([bytes[0], bytes[1]])
}

fn outcome_of(value: &serde_json::Value) -> &str {
    value["outcome"].as_str().unwrap_or_default()
}

#[cfg(all(windows, feature = "tauri-test", debug_assertions))]
mod native_panel;

/* ------------------------------------------------------------------- tests */

/// A meeting that starts, records three drains with live words, and stops,
/// saved whole: the order of every effect, and what is left on disk and in
/// the database.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_only_refuses_live_cloud_before_device_access_and_pins_an_active_meeting() {
    let h = Harness::new().await;
    let policy = h.runtime.policy.processing();
    policy.change().unwrap().commit(true);
    h.rig.edit(|script| script.provider = "openai-realtime");
    let refusal = within(h.start(false)).await.unwrap_err();
    assert!(refusal.contains("Local only"), "{refusal}");
    assert!(h.files().is_empty());
    h.rig.edit(|script| script.provider = "local");
    within(h.start(false)).await.unwrap();
    assert!(policy.change().is_err());
    // An active capture must not disable unrelated dictation and summary
    // preferences. It only pins the profile-wide privacy limit.
    drop(policy.dictation_settings().unwrap());
    drop(policy.summary_settings().unwrap());
    within(h.runtime.stop()).await.unwrap();
    policy.change().unwrap().commit(false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_meeting_is_saved_whole_and_its_effects_happen_in_this_order() {
    let h = Harness::new().await;
    h.rig.edit(|script| {
        script.finals = vec![(1, "first live words"), (5, "second live words")];
    });

    let sources = within(h.start(true)).await.unwrap();
    assert!(sources.microphone && sources.system_audio);
    assert_eq!(
        sources.microphone_name.as_deref(),
        Some("Harness microphone")
    );

    // The first-open order. Today both captures are running, and the
    // recorder has said it is ready, before the panel that indicates a
    // recording is asked to show (plan 2, T4 and T5 change this).
    assert_eq!(
        h.rig.steps(),
        [
            Step::State(MeetingState::Starting),
            Step::Built,
            Step::Connect,
            Step::Window(WindowChange::Show(Mode::Panel)),
            Step::Window(WindowChange::Activatable(true)),
            Step::MicOpened,
            Step::SystemOpened,
            Step::Ready,
            Step::MicStarted,
            Step::SystemStarted,
            Step::Meters { system: true },
            Step::State(MeetingState::Recording),
        ]
    );
    let key = h.recording();
    let wav = h.root.join(&key);
    assert!(
        draft::is_unfinished(&wav),
        "marked unfinished from the start"
    );
    assert!(draft::plan_path(&wav).is_file(), "the plan is beside it");

    h.type_notes("Typed during the meeting").await;
    h.drain(3).await;
    h.rig
        .until("the second live words on screen", |steps| {
            steps.contains(&Step::Transcript("second live words".to_owned()))
        })
        .await;
    assert_eq!(h.runtime.state().await, MeetingState::Recording);

    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        note_id,
        duration_seconds,
        recording_attached,
        transcript_is_partials,
        gaps,
        unwritten_seconds,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(recording_attached);
    assert!(!transcript_is_partials);
    assert_eq!(gaps, 0);
    assert!(unwritten_seconds.abs() < f64::EPSILON);
    // Three drains and Finish's own: four seconds, mixed.
    assert!((duration_seconds - 4.0).abs() < 1e-9, "{duration_seconds}");

    let rows = h.rows().await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (id, content, transcript, trashed) = &rows[0];
    assert_eq!(*id, note_id);
    assert_eq!(content, "Typed during the meeting");
    assert!(transcript
        .as_deref()
        .is_some_and(|text| text.contains("the whole recording, transcribed")));
    assert!(!trashed);
    let attached = kw_notes_core::recordings::get(h.db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attached.storage_key, key);
    assert_eq!(
        h.files(),
        std::slice::from_ref(&key),
        "only the attached WAV is left"
    );

    // The tail, in order. The recorder answers Finish before it lets its
    // captures go (plan 2, T4 separates the two); the live provider finishes
    // before the whole pass; Idle comes after the note.
    let steps = h.rig.steps();
    let at = |step: Step| h.rig.first(&step);
    assert!(at(Step::State(MeetingState::Finishing)) < at(Step::PlacementRemembered));
    assert!(at(Step::PlacementRemembered) < at(Step::Window(WindowChange::Show(Mode::Compact))));
    assert!(at(Step::Replied) < at(Step::PlacementRemembered));
    assert!(at(Step::Finish) < at(Step::SystemReleased));
    assert!(at(Step::MicReleased) < at(Step::Replied));
    assert!(at(Step::SystemReleased) < at(Step::MicReleased));
    assert!(at(Step::Replied) < at(Step::ProviderFinish));
    assert!(at(Step::ProviderFinish) < at(Step::WholePass));
    assert!(at(Step::WholePassDone) < at(Step::NoteCompleted(note_id)));
    assert!(at(Step::NoteCompleted(note_id)) < at(Step::State(MeetingState::Idle)));
    assert!(at(Step::State(MeetingState::Idle)) < at(Step::Window(WindowChange::Hide)));
    let progress: Vec<Option<Stage>> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Progress(stage) => Some(*stage),
            _ => None,
        })
        .collect();
    assert_eq!(
        progress,
        [
            Some(Stage::PreparingRecording),
            Some(Stage::ClosingRecording),
            Some(Stage::FinishingLiveTranscript),
            Some(Stage::TranscribingRecording),
            Some(Stage::SavingNote),
            None,
        ]
    );
    let outcomes: Vec<&serde_json::Value> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Outcome(value) => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcome_of(outcomes[0]), "saved");
    assert_eq!(h.runtime.state().await, MeetingState::Idle);
}

/// A pending answer is never proof that the recorder started or stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_and_stop_do_not_announce_success_before_the_recorder_answers() {
    let h = Harness::new().await;

    h.rig.gates.ready.hold();
    let runtime = Arc::clone(&h.runtime);
    let provider = h.rig.script().provider;
    let starting = tokio::spawn(async move {
        runtime
            .start_authorized(
                provider,
                true,
                MeetingPlan::default(),
                CalendarLinkChoice::default(),
                None,
                None,
            )
            .await
    });
    h.rig.gates.ready.arrivals(1).await;
    assert!(!h.rig.steps().contains(&Step::MicStarted));
    assert!(!h.rig.steps().contains(&Step::SystemStarted));
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(300), h.runtime.state())
            .await
            .unwrap(),
        MeetingState::Starting
    );
    assert_eq!(
        within(h.runtime.status()).await.state,
        MeetingState::Starting
    );
    assert!(!starting.is_finished());
    h.rig.gates.ready.release();
    within(starting).await.unwrap().unwrap();
    assert_eq!(h.runtime.state().await, MeetingState::Recording);

    h.drain(1).await;
    h.rig.gates.reply.hold();
    let runtime = Arc::clone(&h.runtime);
    let stopping = tokio::spawn(async move { runtime.stop().await });
    h.rig.gates.reply.arrivals(1).await;
    // The recording is closed and the answer withheld. Stop's lock is
    // released by now, so the state is answered: finishing. Today Stop itself
    // waits for the answer for as long as it takes (plan 2, T4).
    assert_eq!(within(h.runtime.state()).await, MeetingState::Finishing);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!stopping.is_finished());
    h.rig.gates.reply.release();
    let outcome = within(stopping).await.unwrap().unwrap();
    assert!(
        matches!(outcome, MeetingOutcome::Saved { .. }),
        "{outcome:?}"
    );
}

/// A single-threaded runtime makes a blocking wait visible in the heartbeat.
#[test]
fn start_and_stop_both_leave_the_executor_responsive() {
    const HELD: Duration = Duration::from_millis(300);
    /// Beats strictly inside the hold, away from its edges.
    fn beats_during(beats: &Mutex<Vec<Instant>>, from: Instant) -> usize {
        let (start, end) = (
            from + Duration::from_millis(30),
            from + HELD - Duration::from_millis(30),
        );
        beats
            .lock()
            .unwrap()
            .iter()
            .filter(|beat| **beat > start && **beat < end)
            .count()
    }

    let threaded = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    threaded.block_on(async {
        let h = Harness::new().await;
        let beats: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let heartbeat = tokio::spawn({
            let beats = Arc::clone(&beats);
            async move {
                let mut every = tokio::time::interval(Duration::from_millis(5));
                loop {
                    every.tick().await;
                    beats.lock().unwrap().push(Instant::now());
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(beats.lock().unwrap().len() >= 3, "the heartbeat runs");

        // Start, with the recorder's ready withheld from a plain thread.
        h.rig.gates.ready.hold();
        let rig = Arc::clone(&h.rig);
        let releaser = std::thread::spawn(move || {
            rig.gates.ready.arrivals_blocking(1);
            let from = Instant::now();
            std::thread::sleep(HELD);
            rig.gates.ready.release();
            from
        });
        h.start(false).await.unwrap();
        let from = releaser.join().unwrap();
        assert!(
            beats_during(&beats, from) > 0,
            "Start frees the executor during preparation"
        );

        h.drain(1).await;
        let before = beats.lock().unwrap().len();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(beats.lock().unwrap().len() > before, "it runs again after");

        // Stop, with the recorder's answer to Finish withheld.
        h.rig.gates.reply.hold();
        let rig = Arc::clone(&h.rig);
        let releaser = std::thread::spawn(move || {
            rig.gates.reply.arrivals_blocking(1);
            let from = Instant::now();
            std::thread::sleep(HELD);
            rig.gates.reply.release();
            from
        });
        let outcome = h.runtime.stop().await.unwrap();
        let from = releaser.join().unwrap();
        assert!(
            matches!(outcome, MeetingOutcome::Saved { .. }),
            "{outcome:?}"
        );
        assert!(
            beats_during(&beats, from) > 0,
            "Stop frees the executor during device release"
        );
        heartbeat.abort();
    });
}

/// KNEG-620: bound live samples while continuing to write the complete file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_windowed_transcription_is_bounded_and_resumes_at_the_wav_position() {
    let h = Harness::new().await;
    h.rig.edit(|script| {
        script.finals = vec![(1, "retained words")];
        script.whole = Whole::Fails("synthetic unavailable model");
    });
    within(h.start(true)).await.unwrap();
    let stats = h.stats();
    h.rig.gates.send.hold();
    h.drain(8).await;
    h.rig.gates.send.arrivals(1).await;
    assert_eq!(stats.buffered_bytes(), 8 * DRAIN_BYTES);
    h.drain(8).await;
    assert_eq!(stats.buffered_bytes(), 1_024_000);
    assert_eq!(stats.peak_bytes(), 1_024_000);
    assert_eq!(stats.first_rejected(), Some([128_000, 128_000]));
    assert_eq!(stats.gaps(), 1);
    h.rig.gates.send.release();
    h.rig
        .until("eight accepted ticks", |steps| {
            steps
                .iter()
                .filter(|step| matches!(step, Step::Sent(_)))
                .count()
                == 16
        })
        .await;
    h.rig.edit(|s| s.mic_level = -0.5);
    h.drain(1).await;
    h.rig.edit(|s| s.mic_level = 0.25);
    h.rig
        .until("both sources resumed", |steps| {
            steps.contains(&Step::Resumes(AudioSource::Mic, 16.0_f64.to_bits()))
                && steps.contains(&Step::Resumes(AudioSource::System, 16.0_f64.to_bits()))
        })
        .await;
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        duration_seconds,
        gaps,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(gaps, 1);
    assert!((duration_seconds - 18.0).abs() < 1e-9, "{duration_seconds}");
    assert_eq!(stats.buffered_bytes(), 0);
    assert_eq!(stats.peak_scratch_bytes(), 32_000);
    assert!(h.rig.steps().contains(&Step::Pulse(17)));
    let mut wav = hound::WavReader::open(h.root.join(h.recording())).unwrap();
    assert_eq!(wav.spec().sample_rate, 16_000);
    let mut samples = wav.samples::<i16>().map(Result::unwrap);
    assert_eq!(samples.position(|s| s < 0), Some(16 * SECOND));
    assert_eq!(samples.position(|s| s > 0), Some(SECOND - 1));
    assert_eq!(h.rig.count(|step| matches!(step, Step::Sent(_))), 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn socket_overflow_interrupts_a_stuck_send_without_stopping_the_file() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.provider = "local-streaming");
    kw_storage::settings::set(h.db.pool(), super::LANGUAGE_KEY, &"en")
        .await
        .unwrap();
    within(h.start(true)).await.unwrap();
    h.rig.gates.send.hold();
    h.drain(1).await;
    h.rig.gates.send.arrivals(1).await;
    h.drain(9).await;
    h.rig
        .until("captions stopped", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    let status = h.runtime.status().await;
    assert_eq!(
        status.caption_interruption,
        Some(kw_meeting_core::feed::CaptionInterruption::Overflow)
    );
    assert!(status
        .transcript_failure
        .is_some_and(|s| s.contains("fell behind")));
    assert_eq!(h.stats().gaps(), 1);
    assert_eq!(h.stats().buffered_bytes(), 0);
    h.rig.gates.send.release();
    h.drain(3).await;
    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        duration_seconds,
        unwritten_seconds,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!((duration_seconds - 14.0).abs() < 1e-9, "{duration_seconds}");
    assert!(unwritten_seconds.abs() < f64::EPSILON);
    assert_eq!(h.rig.count(|step| matches!(step, Step::Sent(_))), 0);
    assert_eq!(h.rig.count(|step| matches!(step, Step::Sending(_))), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recorder_loss_after_the_live_provider_exits_is_still_announced() {
    let h = Harness::new().await;
    h.rig.edit(|script| script.fail_on_send = Some(1));
    within(h.start(false)).await.unwrap();
    h.drain(1).await;
    h.rig
        .until("captions stopped", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    h.rig.edit(|script| script.fail_during_capture = true);
    h.rig.tick(1);
    h.rig
        .until("recording stopped", |steps| {
            steps.contains(&Step::State(MeetingState::Stalled))
        })
        .await;
    assert_eq!(h.runtime.state().await, MeetingState::Stalled);
    assert!(!h.rig.steps().contains(&Step::IndicatorLost));
    assert!(matches!(
        within(h.runtime.stop()).await.unwrap(),
        MeetingOutcome::Failed { .. }
    ));
}

/// A provider that accepted words, showed them, and then failed must hand
/// over the retained text even when the offline pass also fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn provider_and_recorder_failure_keep_a_recoverable_snapshot() {
    let h = Harness::new().await;
    h.rig.edit(|script| {
        script.finals = vec![(1, "live words")];
        script.fail_on_send = Some(3);
        script.lose_finish_reply = true;
    });
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.type_notes("last edit").await;
    h.rig
        .until("provider failure", |steps| {
            steps.contains(&Step::ProviderCancel)
        })
        .await;
    assert!(matches!(
        within(h.runtime.stop()).await.unwrap(),
        MeetingOutcome::Failed { message } if message.contains("KW-MTG-03")
    ));
    let reports = serde_json::to_string(&h.runtime.seams.incidents.recent()).unwrap();
    assert!(reports.contains("KW-MTG-03"));
    assert!(
        !reports.contains("last edit")
            && !reports.contains("live words")
            && !reports.contains(".wav")
    );
    let invalid = h
        .runtime
        .recover_recording("SENTINEL_PATH.wav")
        .await
        .unwrap_err();
    assert!(invalid.contains("KW-REC-02"));
    let reports = serde_json::to_string(&h.runtime.seams.incidents.recent()).unwrap();
    assert!(reports.contains("KW-REC-02") && !reports.contains("SENTINEL"));
    let rows = h.restarted().rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "last edit");
    assert!(rows[0].2.as_deref().unwrap().contains("live words"));
    assert_eq!(
        recovery::scan(&h.db, &h.root).await.unwrap()[0].note_id,
        Some(rows[0].0)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_switches_keep_both_devices_and_reopen_with_the_same_timeline() {
    let h = Harness::new().await;
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    kw_storage::settings::set(h.db.pool(), super::LANGUAGE_KEY, &"sv")
        .await
        .unwrap();
    h.rig.edit(|s| {
        s.live_switch = true;
        s.finals = vec![(1, "ett"), (3, "two"), (5, "tre")];
        s.whole = Whole::Fails("exercise live fallback");
    });
    within(h.start(true)).await.unwrap();
    let session = h.runtime.status().await.session_id.unwrap();
    for (revision, language) in [(0, "en"), (2, "sv")] {
        let pending = h
            .runtime
            .change_language(&session, revision, language)
            .await
            .unwrap();
        assert_eq!(pending.requested.as_deref(), Some(language));
        h.drain(1).await;
        h.rig
            .until("language acknowledged on both tracks", |steps| {
                steps
                    .iter()
                    .filter(|s| matches!(s, Step::PlanChanged))
                    .count()
                    >= usize::try_from(revision + 2).unwrap()
            })
            .await;
        let active = h.runtime.status().await.live_language.unwrap();
        assert_eq!(active.current, language);
        assert_eq!(active.revision, revision + 2);
        assert!((active.since_seconds - f64::from(revision / 2 + 1)).abs() < 1e-8);
        assert_eq!(
            h.rig
                .count(|s| matches!(s, Step::MicReleased | Step::SystemReleased)),
            0
        );
    }
    h.drain(1).await;
    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        note_id,
        recording_attached: true,
        transcript_is_partials: true,
        gaps: 0,
        ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        h.rig
            .count(|s| matches!(s, Step::MicReleased | Step::SystemReleased)),
        2
    );
    assert_eq!(h.rig.count(|s| matches!(s, Step::Language(_))), 2);
    assert!(h.rig.steps().contains(&Step::FinalLanguages(
        [(0, "sv"), (16_000, "en"), (32_000, "sv")]
            .map(|(sample, lang)| kw_meeting_core::language::Change {
                sample,
                language: lang.into()
            })
            .into()
    )));
    let reader = hound::WavReader::open(h.root.join(h.recording())).unwrap();
    assert_eq!(reader.duration(), 64_000);
    assert!(reader.into_samples::<i16>().all(|s| s.unwrap() > 0));
    let restarted = h.restarted();
    let row = kw_notes_core::notes::get(restarted.db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert!(row
        .recording_details
        .unwrap()
        .contains("0:00 sv, 0:01 en, 0:02 sv"));
    let words = row.transcript.unwrap();
    for expected in ["ett", "two", "tre"] {
        assert_eq!(words.matches(expected).count(), 1);
    }
    assert_eq!(
        kw_storage::settings::get::<String>(h.db.pool(), super::LANGUAGE_KEY)
            .await
            .unwrap()
            .as_deref(),
        Some("sv")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_language_change_survives_exit_and_recovery_with_the_exact_sample_offset() {
    let h = Harness::new().await;
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    kw_storage::settings::set(h.db.pool(), super::LANGUAGE_KEY, &"sv")
        .await
        .unwrap();
    h.rig.edit(|s| s.live_switch = true);
    within(h.start(true)).await.unwrap();
    h.type_notes("still here").await;
    let key = h.recording();
    let path = h.root.join(&key);
    let id = h.runtime.status().await.session_id.unwrap();
    h.runtime.change_language(&id, 0, "en").await.unwrap();
    h.drain(1).await;
    // A kill during recording must already have a durable boundary. Waiting for
    // end_for_exit alone would miss the crash case.
    let saved = within(async {
        loop {
            // The test reader shares delete access so it does not itself block
            // atomic replacement. Recovery uses the stricter local input handle.
            if let Some(saved) = std::fs::read(path.with_extension("languages.json"))
                .ok()
                .and_then(|bytes| {
                    serde_json::from_slice::<super::language::checkpoint::Saved>(&bytes).ok()
                })
                .filter(|s| s.changes.len() == 2)
            {
                break saved;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!(saved.model, "base");
    assert_eq!(saved.changes[0].language, "sv");
    assert_eq!(saved.changes[1].language, "en");
    assert_eq!(saved.changes[1].sample, 16_000);
    assert!(saved.requested.is_none());
    h.drain(1).await;
    within(h.runtime.end_for_exit()).await;
    let after = h.restarted();
    after.rig.edit(|s| s.whole = Whole::Text("one two"));
    let outcome = within(after.runtime.recover_recording(&key)).await.unwrap();
    let MeetingOutcome::Saved {
        note_id,
        language_notice: None,
        ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert!(after
        .rig
        .steps()
        .contains(&Step::FinalLanguages(saved.changes)));
    let row = kw_notes_core::notes::get(after.db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.content, "still here");
    assert!(row.recording_details.unwrap().contains("0:00 sv, 0:01 en"));
    assert!(!path.with_extension("languages.json").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_language_hint_on_automatic_does_not_force_a_whisper_loan() {
    let h = Harness::new().await;
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    kw_storage::settings::set(h.db.pool(), super::LANGUAGE_KEY, &"sv")
        .await
        .unwrap();
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    within(h.runtime.stop()).await.unwrap();
    assert!(h.rig.steps().contains(&Step::FinalHint("sv".into(), None)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unwritable_language_history_is_visible_and_does_not_hold_the_recorder() {
    let h = Harness::new().await;
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    h.rig.edit(|s| s.live_switch = true);
    within(h.start(true)).await.unwrap();
    let path = h.root.join(h.recording()).with_extension("languages.json");
    std::fs::create_dir(&path).unwrap();
    let id = h.runtime.status().await.session_id.unwrap();
    h.runtime.change_language(&id, 0, "de").await.unwrap();
    h.drain(1).await;
    within(async {
        loop {
            let state = h.runtime.status().await.live_language.unwrap();
            if state.current == "de" && state.warning.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    std::fs::remove_dir(&path).unwrap();
    h.drain(1).await;
    let result = within(h.runtime.stop()).await.unwrap();
    assert!(matches!(result, MeetingOutcome::Saved { .. }), "{result:?}");
    assert!(h.rig.steps().contains(&Step::MicReleased));
    assert!(h.rig.steps().contains(&Step::SystemReleased));
    assert!(!path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delayed_language_change_cannot_affect_another_session_or_interrupt_capture() {
    let h = Harness::new().await;
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    h.rig.edit(|script| {
        script.finals = vec![(1, "words before switching")];
        script.whole = Whole::Fails("local engine unavailable");
    });
    within(h.start(true)).await.unwrap();
    let status = h.runtime.status().await;
    let active = status.live_language.unwrap();
    assert!(active.unavailable.is_none());
    let session = status.session_id.unwrap();
    assert!(h
        .runtime
        .change_language("old-session", active.revision, "sv")
        .await
        .is_err());
    assert!(h
        .runtime
        .change_language(&session, active.revision, "sv,en")
        .await
        .is_err());
    h.rig.gates.send.hold();
    h.drain(1).await;
    h.rig.gates.send.arrivals(1).await;
    let requested = h
        .runtime
        .change_language(&session, active.revision, "sv")
        .await
        .unwrap();
    assert_eq!(requested.current, active.current);
    assert_eq!(requested.requested.as_deref(), Some("sv"));
    assert!(h
        .runtime
        .change_language(&session, active.revision, "de")
        .await
        .is_err());
    h.drain(1).await;
    h.rig.gates.send.release();
    // The test provider refuses language changes. The independent recorder must keep draining.
    h.rig
        .until("the provider refusing to switch", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    h.drain(1).await;
    let status = h.runtime.status().await;
    let language = status.live_language.unwrap();
    assert_eq!(language.current, active.current);
    assert!(language.unavailable.is_some());
    assert!(language.requested.is_none());
    assert!(language.warning.is_some());
    assert!(h
        .runtime
        .change_language(&session, requested.revision, "en")
        .await
        .is_err());
    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        note_id,
        language_notice: Some(ref notice),
        ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert!(notice.contains("last language change"));
    let row = kw_notes_core::notes::get(h.db.pool(), note_id)
        .await
        .unwrap()
        .unwrap();
    assert!(row.recording_details.unwrap().contains(notice.as_str()));
    assert!(
        matches!(
            outcome,
            MeetingOutcome::Saved {
                transcript_is_partials: true,
                recording_attached: true,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(h.rows().await[0]
        .2
        .as_deref()
        .unwrap()
        .contains("words before switching"));
    assert!(h
        .runtime
        .change_language(&session, requested.revision, "en")
        .await
        .is_err());
}

/// Starts "the server" by answering on a port that was already listening.
#[derive(Debug)]
struct StartsAt(u16);

#[async_trait::async_trait]
impl crate::local_model::Revive for StartsAt {
    async fn revive(&self) -> Result<u16, String> {
        Ok(self.0)
    }
}

/// KNEG-722: after cloud captions nothing had started the local model, and
/// the final transcript was given up instead of starting it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_final_transcript_starts_the_local_model_when_none_is_running() {
    use std::io::{Read as _, Write as _};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Audio only goes to a server whose process is known, as a started one is.
    let _peer =
        kw_network_policy::managed_peer::ManagedPeer::register(port, std::process::id()).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4096];
        // The form ends with its boundary and two dashes.
        while !request.ends_with(b"--\r\n") {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0, "the request ended early");
            request.extend_from_slice(&chunk[..read]);
        }
        let body = r#"{"text":"from the recording"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });

    let h = Harness::new().await;
    let path = h.root.join("meeting.wav");
    std::fs::write(&path, kw_audio_core::wav::wrap_pcm(&[0; 32_000], 16_000, 1)).unwrap();
    let runtime = h.with_local_engine(Arc::new(StartsAt(port)));
    let pass = within(runtime.transcribe_whole(&path, None, &[]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pass.text, "from the recording");
    server.join().unwrap();

    // One that can't be started says why.
    let runtime = h.with_local_engine(Arc::new(crate::local_model::RefusesToRevive));
    let error = within(runtime.transcribe_whole(&path, None, &[]))
        .await
        .map(|_| ())
        .unwrap_err();
    assert!(error.contains("could not be started"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shown_live_words_survive_when_the_provider_and_the_whole_pass_fail() {
    let h = Harness::new().await;
    h.rig.edit(|script| {
        script.finals = vec![(1, "words the screen showed")];
        script.fail_on_send = Some(3);
        script.whole = Whole::Fails("the whole-recording engine failed");
    });
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    h.rig
        .until("the live transcription ending", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    let steps = h.rig.steps();
    assert!(steps.contains(&Step::Accepted("words the screen showed")));
    assert!(steps.contains(&Step::Transcript("words the screen showed".to_owned())));
    assert!(steps.contains(&Step::ProviderCancel));
    assert_eq!(
        h.runtime.state().await,
        MeetingState::RecordingWithoutTranscript
    );
    let status = h.runtime.status().await;
    assert!(status
        .transcript_failure
        .as_deref()
        .is_some_and(|reason| reason.contains("the scripted provider failed")));

    let outcome = within(h.runtime.stop()).await.unwrap();
    let MeetingOutcome::Saved {
        transcript_is_partials: true,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    let rows = h.rows().await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0]
        .2
        .as_deref()
        .unwrap()
        .contains("words the screen showed"));
    assert!(h.rig.steps().contains(&Step::WholePass));
    assert_eq!(h.rig.count(|step| *step == Step::ProviderFinish), 0);
    assert!(recovery::scan(&h.db, &h.root).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_final_results_preserve_live_text_with_or_without_typed_notes() {
    for (typed, final_text) in [("", ""), ("typed draft", " \n\t ")] {
        let h = Harness::new().await;
        h.rig.edit(|script| {
            script.finals = vec![(1, "kept live speech")];
            script.whole = Whole::Text(final_text);
        });
        within(h.start(false)).await.unwrap();
        if !typed.is_empty() {
            h.type_notes(typed).await;
        }
        h.drain(2).await;
        let outcome = within(h.runtime.stop()).await.unwrap();
        assert!(
            matches!(
                outcome,
                MeetingOutcome::Saved {
                    transcript_is_partials: true,
                    ..
                }
            ),
            "{outcome:?}"
        );
        let rows = h.rows().await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, typed);
        assert!(rows[0].2.as_deref().unwrap().contains("kept live speech"));
    }
}

/// Trash hides pending audio. The whole pass completes the same note, which
/// cannot be purged while it is in use. Discard cannot reach it after Stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_note_trashed_during_its_save_keeps_its_recording_without_a_duplicate() {
    let h = Harness::new().await;
    within(h.start(false)).await.unwrap();
    h.type_notes("Typed before the pass").await;
    h.drain(2).await;

    h.rig.gates.whole.hold();
    let runtime = Arc::clone(&h.runtime);
    let stopping = tokio::spawn(async move { runtime.stop().await });
    h.rig.gates.whole.arrivals(1).await;
    let key = h.recording();
    let provisional = kw_notes_core::provisional::note_for(h.db.pool(), &key)
        .await
        .unwrap()
        .expect("the note saved at Stop, before the whole pass");

    // KNEG-631: nothing can end the save early.
    assert_eq!(
        h.runtime.cancel().await.unwrap_err(),
        "no meeting is being recorded"
    );
    assert_eq!(h.runtime.state().await, MeetingState::Finishing);
    assert!(h.runtime.recoverable_recordings().await.unwrap().is_empty());

    assert!(kw_notes_core::trash::trash(h.db.pool(), provisional)
        .await
        .unwrap());
    // Today (plan 2, T2): the claim of a note in Trash is not seen, so the
    // recording is listed as one with no note while it is being saved.
    let listed = recovery::scan(&h.db, &h.root).await.unwrap();
    assert!(listed.is_empty());
    assert!(
        kw_notes_core::recordings::delete_forever(h.db.pool(), provisional, &h.root)
            .await
            .is_err()
    );

    h.rig.gates.whole.release();
    let outcome = within(stopping).await.unwrap().unwrap();
    let MeetingOutcome::Saved { note_id, .. } = outcome else {
        panic!("{outcome:?}");
    };
    // Today (plan 2, T3): a second note, and the first left in Trash.
    assert_eq!(note_id, provisional);
    let rows = h.rows().await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].0, rows[0].3), (provisional, true));
    assert_eq!(rows[0].1, "Typed before the pass");
    assert!(kw_notes_core::trash::restore(h.db.pool(), note_id)
        .await
        .unwrap());
    assert_eq!(
        kw_notes_core::recordings::playable_key(h.db.pool(), note_id)
            .await
            .unwrap(),
        Some(key)
    );
}

/// Discard deletes the recording and everything beside it, and keeps what
/// was typed as a note of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discard_deletes_the_recording_and_keeps_the_typed_notes_as_a_note() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.type_notes("Keep these words").await;
    h.drain(2).await;

    within(h.runtime.cancel()).await.unwrap();

    assert!(h.files().is_empty(), "{:?}", h.files());
    let rows = h.rows().await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, "Keep these words");
    assert_eq!(rows[0].2, None, "no transcript");
    let at = |step: Step| h.rig.first(&step);
    assert!(at(Step::Cancel) < at(Step::Discarding));
    assert!(at(Step::Discarding) < at(Step::Replied));
    let steps = h.rig.steps();
    assert!(steps.contains(&Step::ProviderCancel));
    assert!(!steps.contains(&Step::ProviderFinish));
    assert!(!steps.contains(&Step::WholePass));
    let outcome = steps
        .iter()
        .find_map(|step| match step {
            Step::Outcome(value) => Some(value.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(outcome_of(&outcome), "cancelled");
    assert_eq!(outcome["noteId"].as_i64(), Some(rows[0].0));
    assert_eq!(h.runtime.state().await, MeetingState::Idle);
}

#[tokio::test]
async fn a_delayed_writer_after_device_release_never_claims_capture_is_still_on() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig.gates.reply.hold();
    let runtime = Arc::clone(&h.runtime);
    let stopping = tokio::spawn(async move { runtime.stop().await });
    h.rig.gates.reply.arrivals(1).await;
    h.rig
        .until("both inputs closed", |steps| {
            steps.contains(&Step::Progress(Some(Stage::ClosingRecording)))
        })
        .await;
    assert!(h.rig.steps().contains(&Step::MicReleased));
    assert!(h.rig.steps().contains(&Step::SystemReleased));
    assert!(!stopping.is_finished());
    assert!(h.runtime.recoverable_recordings().await.unwrap().is_empty());
    h.rig.gates.reply.release();
    within(stopping).await.unwrap().unwrap();
}

/// Exit keeps the recording, the typed notes, the plan and the unfinished
/// marker, and makes no note; the application started again recovers them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_releases_both_devices_and_saves_the_last_draft_despite_a_held_write() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    let session = h.runtime.status().await.session_id.unwrap();
    h.type_notes("earlier").await;
    let write = h.notes.hold_writes().await;
    h.notes.stage(&session, 2, "staged".into()).unwrap();
    assert!(h
        .runtime
        .stop_session(Some("previous".to_owned()), None)
        .await
        .is_err());
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    h.drain(1).await;
    let runtime = Arc::clone(&h.runtime);
    let id = session.clone();
    let stopping = tokio::spawn(async move {
        runtime
            .stop_session(Some(id), Some((3, "last edit".to_owned())))
            .await
    });
    h.rig
        .until("both inputs dropped", |steps| {
            steps.contains(&Step::MicReleased)
                && steps.contains(&Step::SystemReleased)
                && steps.contains(&Step::State(MeetingState::Finishing))
        })
        .await;
    assert_eq!(
        h.notes.pending(None),
        Some((session.clone(), "last edit".into()))
    );
    assert!(h.runtime.stop().await.is_err());
    h.runtime.end_for_exit().await;
    assert_eq!(h.rig.count(|step| *step == Step::Finish), 1);
    // Keep the sidecar blocked even while waiting for the SQLite result.
    let outcome = within(stopping).await.unwrap().unwrap();
    assert!(
        matches!(outcome, MeetingOutcome::Saved { .. }),
        "{outcome:?}"
    );
    drop(write);
    assert_eq!(h.rows().await[0].1, "last edit");
    assert_eq!(h.notes.pending(None), None);
    assert!(h.notes.stage(&session, 4, "late".into()).is_err());
    assert!(!draft::sidecar_path(&h.root.join(h.recording())).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unconfirmed_stop_is_reported_without_claiming_capture_ended() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    h.rig.gates.release.hold();
    let runtime = Arc::clone(&h.runtime);
    let stopping = tokio::spawn(async move { runtime.stop().await });
    h.rig
        .until("stop warning", |steps| {
            steps.contains(&Step::Progress(Some(Stage::StopUnconfirmed)))
        })
        .await;
    assert_eq!(h.runtime.state().await, MeetingState::Finishing);
    assert_eq!(
        h.rig
            .count(|step| *step == Step::Progress(Some(Stage::FinishingLiveTranscript))),
        0
    );
    h.rig.gates.release.release();
    within(stopping).await.unwrap().unwrap();
    assert_eq!(h.runtime.state().await, MeetingState::Idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exit_with_a_blocked_sidecar_preserves_the_final_edit_in_the_recoverable_note() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.type_notes("Earlier text").await;
    h.drain(1).await;
    let key = h.recording();
    let path = h.root.join(&key);
    let id = super::calendar_link::session_id(&path).unwrap();
    let guard = h.notes.hold_writes().await;
    h.notes.stage(&id, 2, "Last staged edit".into()).unwrap();
    within(h.runtime.end_for_exit()).await;
    assert!(h.rig.steps().contains(&Step::MicReleased));
    assert!(h.rig.steps().contains(&Step::SystemReleased));
    drop(guard);
    assert_eq!(
        std::fs::read_to_string(draft::sidecar_path(&path)).unwrap(),
        "Earlier text"
    );
    assert!(h.notes.pending(None).is_none());
    let after = h.restarted();
    let rows = after.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "Last staged edit");
    let listed = after.runtime.recoverable_recordings().await.unwrap();
    assert_eq!(listed[0].note_id, Some(rows[0].0));
    within(after.runtime.recover_recording(&key)).await.unwrap();
    let stored = after.rows().await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].0, rows[0].0);
    assert_eq!(stored[0].1, "Last staged edit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exit_keeps_the_recording_and_notes_and_a_restart_recovers_them() {
    let h = Harness::new().await;
    within(h.start(true)).await.unwrap();
    h.type_notes("Typed before exit").await;
    h.drain(2).await;

    h.rig.gates.flush.hold();
    let runtime = Arc::clone(&h.runtime);
    let exiting = tokio::spawn(async move { runtime.end_for_exit().await });
    h.rig.gates.flush.arrivals(1).await;
    // The window is asked for its last notes before the recorder closes.
    h.rig
        .until("devices released before the exit flush", |steps| {
            steps.contains(&Step::MicReleased)
        })
        .await;
    assert_eq!(h.rig.count(|step| *step == Step::Finish), 1);
    h.rig.gates.flush.release();
    within(exiting).await.unwrap();

    let key = h.recording();
    let stem = key.trim_end_matches(".wav");
    let mut expected = vec![
        key.clone(),
        format!("{stem}.meeting.json"),
        format!("{stem}.notes.md"),
        format!("{stem}.unfinished"),
    ];
    expected.sort();
    assert_eq!(h.files(), expected);
    let wav = h.root.join(&key);
    assert_eq!(
        std::fs::read_to_string(draft::sidecar_path(&wav)).unwrap(),
        "Typed before exit"
    );
    assert!(h.rows().await.is_empty());
    assert!(!h.rig.steps().contains(&Step::WholePass));
    // Left finishing on purpose: the process is ending.
    assert_eq!(h.runtime.state().await, MeetingState::Finishing);
    let listed = recovery::scan(&h.db, &h.root).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].has_notes && listed[0].unfinished);
    assert_eq!(listed[0].note_id, None);

    let after = h.restarted();
    after
        .rig
        .edit(|script| script.whole = Whole::Text("recovered words"));
    let offered = after.runtime.recoverable_recordings().await.unwrap();
    assert_eq!(offered.len(), 1);
    let outcome = within(after.runtime.recover_recording(&key)).await.unwrap();
    let MeetingOutcome::Saved {
        note_id,
        duration_seconds,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    // Two drains and Finish's own.
    assert!((duration_seconds - 3.0).abs() < 1e-9, "{duration_seconds}");
    let rows = after.rows().await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, note_id);
    assert_eq!(rows[0].1, "Typed before exit");
    assert!(rows[0]
        .2
        .as_deref()
        .is_some_and(|text| text.contains("recovered words")));
    assert!(recovery::scan(&after.db, &after.root)
        .await
        .unwrap()
        .is_empty());
}

/// A microphone that can't be opened fails Start with its own words, closes
/// the provider that was already connected, leaves nothing on disk, and
/// leaves the runtime free to start again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_microphone_that_cannot_open_fails_start_and_leaves_nothing_behind() {
    let h = Harness::new().await;
    h.rig
        .edit(|script| script.mic_error = Some("no such device"));
    let refused = within(h.start(true)).await.unwrap_err();
    assert!(refused.starts_with("the microphone could not be opened: no such device"));
    let rows = serde_json::to_value(h.runtime.seams.incidents.recent()).unwrap();
    assert_eq!(rows[0]["code"], "KW-MTG-02");
    let id = rows[0]["reference"].as_str().unwrap();
    assert!(refused.ends_with(&format!("(KW-MTG-02 / {})", &id[..10])));
    assert!(refused.contains("microphone permissions"));
    assert!(!rows.to_string().contains("no such device"));
    assert_eq!(
        h.rig.steps(),
        [
            Step::State(MeetingState::Starting),
            Step::Built,
            Step::Connect,
            Step::Window(WindowChange::Show(Mode::Panel)),
            Step::Window(WindowChange::Activatable(true)),
            Step::MicOpened,
            Step::ProviderCancel,
            Step::State(MeetingState::Idle),
            Step::Window(WindowChange::Hide),
            Step::Window(WindowChange::Activatable(false)),
        ]
    );
    assert!(h.files().is_empty(), "{:?}", h.files());
    assert_eq!(h.runtime.state().await, MeetingState::Idle);

    h.rig.edit(|script| script.mic_error = None);
    within(h.start(false)).await.unwrap();
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    within(h.runtime.cancel()).await.unwrap();
}

/// The streaming server's lease comes back however a meeting ends, including
/// one that never got under way (KNEG-610).
#[tokio::test]
async fn every_ending_gives_the_streaming_server_back() {
    let returned = |h: &Harness| {
        let stream = Arc::clone(h.rig.stream.get().unwrap());
        within(async move {
            while stream.is_leased().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    let h = Harness::new().await;
    let leased = || h.rig.stream.get().unwrap().is_leased();

    h.rig
        .edit(|script| script.mic_error = Some("no such device"));
    within(h.start(true)).await.unwrap_err();
    assert_eq!(h.rig.count(|step| matches!(step, Step::Built)), 1);
    returned(&h).await;
    h.rig.edit(|script| script.mic_error = None);

    within(h.start(true)).await.unwrap();
    assert!(leased().await);
    h.drain(1).await;
    within(h.runtime.stop()).await.unwrap();
    returned(&h).await;

    within(h.start(true)).await.unwrap();
    assert!(leased().await);
    within(h.runtime.cancel()).await.unwrap();
    returned(&h).await;

    within(h.start(true)).await.unwrap();
    assert!(leased().await);
    within(h.runtime.end_for_exit()).await;
    returned(&h).await;
}

#[tokio::test]
async fn a_missing_indicator_prevents_any_device_open() {
    let h = Harness::new().await;
    h.rig.edit(|s| s.indicator_missing = true);
    assert!(within(h.start(true)).await.is_err());
    assert!(!h.rig.steps().contains(&Step::MicOpened));
    assert_eq!(h.runtime.state().await, MeetingState::Idle);
    assert!(h.files().is_empty());
}

#[tokio::test]
async fn loss_of_the_indicator_closes_capture_and_keeps_the_note_once() {
    let h = Harness::new().await;
    h.start(true).await.unwrap();
    h.type_notes("Do not drop these words").await;
    h.drain(1).await;
    h.rig.edit(|s| s.indicator_missing = true);
    h.rig
        .until("saved after the indicator failed", |trace| {
            trace.iter().any(|e| matches!(e, Step::Outcome(_)))
        })
        .await;
    assert_eq!(h.rig.count(|event| matches!(event, Step::IndicatorLost)), 1);
    assert_eq!(h.rig.count(|event| matches!(event, Step::Outcome(_))), 1);
    assert!(h.rig.steps().contains(&Step::MicReleased));
    assert!(h.rig.steps().contains(&Step::SystemReleased));
    assert_eq!(h.rows().await[0].1, "Do not drop these words");
}

#[tokio::test]
async fn exit_while_preparing_wakes_start_and_never_plays_a_late_stream() {
    let h = Harness::new().await;
    h.rig.gates.mic_open.hold();
    let runtime = Arc::clone(&h.runtime);
    let task = tokio::spawn(async move {
        runtime
            .start(
                "local",
                true,
                MeetingPlan::default(),
                CalendarLinkChoice::default(),
            )
            .await
    });
    h.rig.gates.mic_open.arrivals(1).await;
    assert_eq!(within(h.runtime.state()).await, MeetingState::Starting);
    within(h.runtime.end_for_exit()).await;
    h.rig.gates.mic_open.release();
    assert!(within(task).await.unwrap().is_err());
    assert!(h.start(false).await.is_err());
    assert!(!h.rig.steps().contains(&Step::MicStarted));
    assert!(h.files().is_empty());
}

#[tokio::test]
async fn abandoned_start_is_owned_and_access_is_checked_only_until_activation() {
    for before_grant in [true, false] {
        let h = Harness::new().await;
        let guard = Arc::new(kw_local_api::discovery::AccessGuard::new(
            h.root.join("fake"),
            kw_local_api::Permissions::OwnerOnly,
        ));
        let api = Arc::clone(&guard);
        let runtime = Arc::clone(&h.runtime);
        let gate = if before_grant {
            &h.rig.gates.mic_open
        } else {
            &h.rig.gates.mic_start
        };
        gate.hold();
        let task = tokio::spawn(async move {
            runtime
                .start_authorized(
                    "local",
                    true,
                    MeetingPlan::default(),
                    CalendarLinkChoice::default(),
                    None,
                    Some(api),
                )
                .await
        });
        gate.arrivals(1).await;
        task.abort();
        guard.revoke();
        gate.release();
        let state = if before_grant {
            MeetingState::Idle
        } else {
            MeetingState::Recording
        };
        h.rig
            .until("owned startup settled", |trace| {
                trace.contains(&Step::State(state))
            })
            .await;
        assert_eq!(h.rig.steps().contains(&Step::MicStarted), !before_grant);
        if before_grant {
            assert!(h.files().is_empty());
        } else {
            assert_eq!(h.runtime.state().await, MeetingState::Recording);
            h.runtime.stop().await.unwrap();
        }
    }
}
