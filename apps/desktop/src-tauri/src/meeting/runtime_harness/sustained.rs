//! End-to-end synthetic workload. The clock can run quickly or at wall time.
//! No desktop devices, network provider, private database or clipboard.
use super::*;
use kw_notes_core::{activity, notes, summary};
use serde_json::json;

mod dictation;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Meeting benchmark via tools/ci/performance.mjs"]
async fn stop_benchmark() {
    let h = Harness::new().await;
    h.rig.edit(|s| {
        s.finals = vec![
            (1, "Opening words"),
            (30, "Decision made"),
            (59, "Last words"),
        ];
        s.whole = Whole::Text("Opening words. Decision made. Last words.");
    });
    within(h.start(true)).await.unwrap();
    h.type_notes("Benchmark meeting").await;
    for _ in 1..60 {
        clear_trace(&h);
        h.drain(1).await;
        h.rig
            .until("both audio blocks", |trace| {
                trace.contains(&Step::Sent(AudioSource::Mic))
                    && trace.contains(&Step::Sent(AudioSource::System))
            })
            .await;
    }
    let now = Instant::now();
    let result = within(h.runtime.stop()).await.unwrap();
    let us = now.elapsed().as_micros();
    let MeetingOutcome::Saved {
        note_id,
        duration_seconds,
        recording_path,
        recording_attached: true,
        gaps: 0,
        unwritten_seconds: 0.0,
        ..
    } = result
    else {
        panic!("{result:?}")
    };
    assert!((duration_seconds - 60.0).abs() < 0.0001);
    assert_eq!(
        hound::WavReader::open(recording_path).unwrap().duration(),
        60 * 16_000
    );
    h.db.close().await;
    let db = Db::open(&h.dir.path().join("knegiswhisper.db"))
        .await
        .unwrap();
    let row = notes::get(db.pool(), note_id).await.unwrap().unwrap();
    assert_eq!(row.content, "Benchmark meeting");
    assert!(h.rig.steps().contains(&Step::WholePassDone));
    assert!(row
        .transcript
        .as_deref()
        .unwrap()
        .contains("Opening words. Decision made. Last words."));
    db.close().await;
    println!("KW_BENCH {}", json!({"stopUs":us,"seconds":60}));
}

fn report(value: serde_json::Value) {
    println!("KW_PROFILE {value}");
}

fn level(second: u32) -> f32 {
    // One different signed value per second. Fractions have an exact binary
    // representation. One constant system track is added by MixFeed.
    f32::from(i16::try_from(second).unwrap()) / 16384.0 - 0.4
}

fn verify_audio(path: &Path, seconds: u32) {
    let reader = hound::WavReader::open(path).unwrap();
    assert_eq!(reader.spec().sample_rate, 16_000);
    assert_eq!(reader.duration(), seconds * 16_000);
    let mut samples = reader.into_samples::<i16>();
    for tick in 0..seconds {
        let expected = kw_audio_core::wav::encode_pcm(&[level(tick) + 0.1]);
        let word = i16::from_le_bytes(expected.first_chunk().copied().unwrap());
        for _ in 0..SECOND {
            assert_eq!(
                samples.next().unwrap().unwrap(),
                word,
                "lost, duplicated or shifted audio at second {tick}"
            );
        }
    }
    assert!(samples.next().is_none());
}

async fn process_in_background(db: Db, mut jobs: mpsc::Receiver<()>) -> usize {
    let id = notes::create(
        db.pool(),
        &notes::NewNote {
            title: "Workload fixture".into(),
            note_type: Some("meeting".into()),
            transcript: Some(
                r#"[{"text":"The team will meet on Friday.","timestamp":0.0}]"#.into(),
            ),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let settings = summary::SummarySettings {
        provider: "local".into(),
        model: "synthetic".into(),
        ..Default::default()
    };
    let mut count = 0;
    while jobs.recv().await.is_some() {
        summary::enqueue(
            db.pool(),
            id,
            &settings,
            i64::try_from(count).unwrap(),
            false,
            false,
        )
        .await
        .unwrap();
        let job = summary::claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(job.note_id, id);
        assert!(activity::list(db.pool())
            .await
            .unwrap()
            .iter()
            .any(|r| r.note_id == Some(id) && r.stage == "processing"));
        summary::finish(
            db.pool(),
            &job,
            "The next meeting is Friday.",
            &[],
            &[],
            "en",
        )
        .await
        .unwrap();
        count += 1;
        assert_eq!(
            summary::state(db.pool(), id).await.unwrap().revision,
            i64::try_from(count).unwrap()
        );
    }
    assert!(summary::claim(db.pool()).await.unwrap().is_none());
    count
}

fn clear_trace(h: &Harness) {
    // Retaining a test trace for every event would defeat a steady-state measurement.
    h.rig.trace.lock().unwrap().clear();
}

async fn check_released(h: &Harness, owners: usize) {
    // The test devices and provider each hold the rig until dropped.
    within(async {
        while Arc::strong_count(&h.rig) > owners {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    assert_eq!(h.stats().buffered_bytes(), 0);
    for step in [Step::MicReleased, Step::SystemReleased] {
        assert_eq!(h.rig.count(|seen| seen == &step), 1);
    }
}

async fn cycle(h: &Harness, round: usize) {
    clear_trace(h);
    let owners = Arc::strong_count(&h.rig);
    let fault = round % 3 == 2;
    h.rig.edit(|s| {
        *s = Script::default();
        if fault {
            s.fail_on_send = Some(1);
        }
    });
    within(h.start(true)).await.unwrap();
    h.drain(2).await;
    if fault {
        h.rig
            .until("interrupted provider", |trace| {
                trace.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
            })
            .await;
    }
    if round % 3 == 1 {
        within(h.runtime.cancel()).await.unwrap();
    } else {
        let saved = within(h.runtime.stop()).await.unwrap();
        assert!(
            matches!(
                saved,
                MeetingOutcome::Saved {
                    recording_attached: true,
                    ..
                }
            ),
            "{saved:?}"
        );
    }
    assert_eq!(h.runtime.state().await, MeetingState::Idle);
    check_released(h, owners).await;
}

async fn meeting(h: &Harness, seconds: u32, pace_ms: u64) {
    clear_trace(h);
    let owners = Arc::strong_count(&h.rig);
    *h.runtime.local.model.write().unwrap() = Some("base".into());
    kw_storage::settings::set(h.db.pool(), super::super::LANGUAGE_KEY, &"sv")
        .await
        .unwrap();
    h.rig.edit(|s| {
        *s = Script::default();
        // This provider combines simulated switch and rotation events for
        // stress coverage. The real adapters support them separately.
        s.rotate_clock = true;
        s.live_switch = true;
        s.finals = vec![
            (1, "opening"),
            (usize::try_from(seconds).unwrap(), "middle"),
        ];
    });
    within(h.start(true)).await.unwrap();
    let id = h.runtime.status().await.session_id.unwrap();
    h.type_notes("Original notes").await;
    let stats = h.stats();
    let (send, jobs) = mpsc::channel(2);
    let background = tokio::spawn(process_in_background(h.db.clone(), jobs));
    let start = tokio::time::Instant::now();
    let mut submitted = 0;
    for tick in 0..seconds - 1 {
        if pace_ms > 0 {
            tokio::time::sleep_until(
                start + Duration::from_millis((u64::from(tick) + 1) * pace_ms),
            )
            .await;
        }
        if tick == seconds / 3 || tick == 2 * seconds / 3 {
            let (revision, language) = if tick == seconds / 3 {
                (0, "en")
            } else {
                (2, "sv")
            };
            h.runtime
                .change_language(&id, revision, language)
                .await
                .unwrap();
        }
        h.rig.edit(|s| s.mic_level = level(tick));
        h.drain(1).await;
        h.rig
            .until("both audio blocks", |trace| {
                trace.contains(&Step::Sent(AudioSource::Mic))
                    && trace.contains(&Step::Sent(AudioSource::System))
            })
            .await;
        if tick.is_multiple_of(30) {
            within(send.send(())).await.unwrap();
            submitted += 1;
        }
        if tick.is_multiple_of(300) {
            report(
                json!({"phase":"recording","elapsedSeconds":tick,"peakQueueBytes":stats.peak_bytes(),"gaps":stats.gaps()}),
            );
        }
        clear_trace(h);
    }
    h.rig.edit(|s| s.mic_level = level(seconds - 1));
    if pace_ms > 0 {
        tokio::time::sleep_until(start + Duration::from_millis(u64::from(seconds) * pace_ms)).await;
    }
    let stop = Instant::now();
    let result = within(h.runtime.stop()).await.unwrap();
    let stop_ms = stop.elapsed().as_secs_f64() * 1000.0;
    let MeetingOutcome::Saved {
        note_id,
        duration_seconds,
        recording_path,
        reconnects,
        gaps: 0,
        unwritten_seconds: 0.0,
        language_notice: None,
        ..
    } = result
    else {
        panic!("{result:?}")
    };
    if seconds > 3600 {
        assert!(reconnects >= 1);
    }
    assert!((duration_seconds - f64::from(seconds)).abs() < 0.0001);
    check_released(h, owners).await;
    assert_eq!(stats.gaps(), 0);
    assert!(stats.peak_bytes() <= 1_024_000);
    assert!(stats.peak_scratch_bytes() <= 64_000);
    let row = notes::get(h.db.pool(), note_id).await.unwrap().unwrap();
    assert_eq!(row.content, "Original notes");
    let details = row.recording_details.unwrap();
    assert!(
        details.contains(" en,") && details.contains(" sv"),
        "{details}"
    );
    drop(send);
    let completed = within(background).await.unwrap();
    assert_eq!(completed, submitted);
    verify_audio(Path::new(&recording_path), seconds);
    report(
        json!({"phase":"verified","seconds":seconds,"paceMs":pace_ms,"mixedSamples":seconds*16_000,
        "queueGaps":stats.gaps(),"peakQueueBytes":stats.peak_bytes(),"peakScratchBytes":stats.peak_scratch_bytes(),
        "reconnects":reconnects,"backgroundSummaries":completed,"stopMs":stop_ms}),
    );
}

async fn run(seconds: u32, pace_ms: u64, cycles: usize) {
    let h = Harness::new().await;
    for i in 0..3 {
        cycle(&h, i).await;
    }
    dictation::exercise(&h.db, 12).await;
    report(json!({"phase":"warm"}));
    for round in 0..cycles {
        cycle(&h, round).await;
    }
    dictation::exercise(&h.db, cycles * 5).await;
    report(json!({"phase":"cycles","count":cycles}));
    meeting(&h, seconds, pace_ms).await;
    dictation::exercise(&h.db, cycles * 5).await;
    for round in 0..cycles {
        cycle(&h, round).await;
    }
    let owners = Arc::strong_count(&h.rig);
    clear_trace(&h);
    h.rig.edit(|s| *s = Script::default());
    within(h.start(true)).await.unwrap();
    h.drain(1).await;
    within(h.runtime.end_for_exit()).await;
    check_released(&h, owners).await;
    let after = h.restarted();
    let pending = after.runtime.recoverable_recordings().await.unwrap();
    assert_eq!(pending.len(), 1);
    let outcome = within(
        after
            .runtime
            .recover_recording(&pending.first().unwrap().storage_key),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, MeetingOutcome::Saved { .. }));
    assert!(after
        .runtime
        .recoverable_recordings()
        .await
        .unwrap()
        .is_empty());
    drop(after);
    h.db.close().await;
    report(json!({"phase":"released","cycles":cycles*2,"exitRecovery":true}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sustained_smoke() {
    run(15, 0, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Long synthetic workload, measured by tools/ci/sustained.ps1"]
async fn sustained_workflows() {
    let seconds = std::env::var("KW_SOAK_SECONDS").map_or(7200, |s| s.parse::<u32>().unwrap());
    assert!((3601..=10800).contains(&seconds));
    let pace_ms = if std::env::var("KW_SOAK_REALTIME").as_deref() == Ok("1") {
        1000
    } else {
        0
    };
    run(seconds, pace_ms, 60).await;
    // Give the external sampler a chance to read the final counters before exit.
    tokio::time::sleep(Duration::from_millis(500)).await;
}
