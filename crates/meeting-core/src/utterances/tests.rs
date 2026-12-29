//! The reducer, driven through the production parsers wherever a provider is
//! involved, and the live path beside it.

use serde_json::json;

use super::*;
use crate::{assemblyai, deepgram, openai};

const MIC: AudioSource = AudioSource::Mic;
const SYSTEM: AudioSource = AudioSource::System;

/* ------------------------------------------------------------- fixtures */

fn oa_delta(item: &str, delta: &str) -> String {
    json!({
        "type": "conversation.item.input_audio_transcription.delta",
        "item_id": item, "content_index": 0, "delta": delta,
    })
    .to_string()
}

fn oa_done(item: &str, text: &str) -> String {
    json!({
        "type": "conversation.item.input_audio_transcription.completed",
        "item_id": item, "content_index": 0, "transcript": text,
    })
    .to_string()
}

fn aai(turn: u64, text: &str, end_of_turn: bool) -> String {
    json!({"type": "Turn", "turn_order": turn, "transcript": text, "end_of_turn": end_of_turn})
        .to_string()
}

fn dg(start: f64, text: &str, is_final: bool) -> String {
    json!({
        "type": "Results", "channel_index": [0, 1], "start": start, "duration": 1.0,
        "is_final": is_final, "channel": {"alternatives": [{"transcript": text}]},
    })
    .to_string()
}

/// The frame the OpenAI reader keeps for one wire message.
fn openai_frame(wire: &str) -> Frame {
    match openai::interpret(wire) {
        openai::Incoming::Transcript {
            text,
            is_final,
            key,
        } => openai::frame(text, is_final, key),
        other => panic!("{wire}: {other:?}"),
    }
}

fn assemblyai_frame(wire: &str) -> Frame {
    match assemblyai::interpret(wire) {
        assemblyai::Incoming::Transcript {
            text,
            is_final,
            speaker,
            key,
        } => assemblyai::frame(text, is_final, speaker, key),
        other => panic!("{wire}: {other:?}"),
    }
}

fn deepgram_frame(wire: &str) -> Frame {
    match deepgram::interpret(wire) {
        deepgram::Incoming::Transcript {
            text,
            is_final,
            speaker,
            key,
        } => deepgram::frame(text, is_final, speaker, key),
        other => panic!("{wire}: {other:?}"),
    }
}

/// A frame built directly, for the budget cases.
fn keyed(key: &str, text: &str, revision: Revision) -> Frame {
    Frame {
        text: text.to_owned(),
        speaker: None,
        key: Some(key.to_owned()),
        revision,
    }
}

fn anonymous(text: &str, revision: Revision) -> Frame {
    Frame {
        text: text.to_owned(),
        speaker: None,
        key: None,
        revision,
    }
}

/// Two readers on one store, as a session has.
struct Session {
    store: Arc<Utterances>,
    live: Option<crate::live::Receiver>,
    sink: crate::live::Sender,
    mic: Reader,
    system: Reader,
    clock: f64,
}

impl Session {
    fn new() -> Self {
        let store = Arc::new(Utterances::default());
        let (sink, live) = crate::live::channel();
        let reader = |source| Reader {
            source,
            generation: store.generation(),
            store: Arc::clone(&store),
            live: Some(sink.clone()),
        };
        let mic = reader(MIC);
        let system = reader(SYSTEM);
        Self {
            store,
            live: Some(live),
            sink,
            mic,
            system,
            clock: 0.0,
        }
    }

    /// Open a new socket for `source`, as an OpenAI rotation does.
    fn rotate(&mut self, source: AudioSource) {
        let reader = Reader {
            source,
            generation: self.store.generation(),
            store: Arc::clone(&self.store),
            live: Some(self.sink.clone()),
        };
        match source {
            AudioSource::Mic => self.mic = reader,
            AudioSource::System => self.system = reader,
        }
    }

    fn send(&mut self, source: AudioSource, frame: Frame) {
        self.clock += 1.0;
        match source {
            AudioSource::Mic => self.mic.receive(frame, self.clock),
            AudioSource::System => self.system.receive(frame, self.clock),
        }
    }

    fn live(&mut self) -> Vec<TranscriptEvent> {
        let mut out = Vec::new();
        if let Some(live) = self.live.as_mut() {
            while let Ok(event) = live.try_recv() {
                out.push(event);
            }
        }
        out
    }

    fn finish(&self) -> Finished {
        self.store.finish()
    }

    fn room(&self) -> usize {
        MAX_TRANSCRIPT_BYTES - self.store.lock().bytes
    }

    fn counts(&self, source: AudioSource) -> Counts {
        self.store.lock().capture(source).counts
    }
}

fn rows(finished: &Finished) -> Vec<(AudioSource, &str, bool)> {
    finished
        .events
        .iter()
        .map(|event| (event.source, event.text.as_str(), event.is_final))
        .collect()
}

/// Fill the retained store until only `room` bytes are left, with one slot on
/// a key no test uses.
fn leave_room(session: &Session, room: usize) {
    let key = "filler";
    let text = "x".repeat(MAX_TRANSCRIPT_BYTES - session.store.lock().bytes - room - key.len());
    session
        .store
        .apply(MIC, 0, keyed(key, &text, Revision::SetFinal), 0.0);
    assert_eq!(session.room(), room);
}

/// The rows other than the filler.
fn spoken(finished: &Finished) -> Vec<(AudioSource, &str, bool)> {
    rows(finished)
        .into_iter()
        .filter(|(_, text, _)| !text.starts_with("xxxx"))
        .collect()
}

/* ------------------------------------------------- one row per utterance */

#[test]
fn interleaved_mic_and_system_deltas_become_one_row_per_utterance_in_arrival_order() {
    let mut session = Session::new();
    // The same item ID on both captures: keys are scoped by capture.
    session.send(MIC, openai_frame(&oa_delta("item_1", "Hello")));
    session.send(SYSTEM, openai_frame(&oa_delta("item_1", "Good")));
    session.send(MIC, openai_frame(&oa_delta("item_1", " there.")));
    session.send(SYSTEM, openai_frame(&oa_delta("item_1", " morning.")));
    session.send(SYSTEM, openai_frame(&oa_done("item_1", "Good morning.")));
    session.send(MIC, openai_frame(&oa_done("item_1", "Hello there.")));

    let finished = session.finish();
    assert_eq!(
        rows(&finished),
        vec![(MIC, "Hello there.", true), (SYSTEM, "Good morning.", true)]
    );
    assert_eq!(finished.gaps, 0);
    assert_eq!(finished.events[0].timestamp, 1.0, "the first frame's time");
    assert_eq!(finished.events[1].timestamp, 2.0);
    assert_eq!(session.live().len(), 6, "the live stream is unchanged");
}

#[test]
fn the_same_words_said_twice_under_two_keys_are_two_rows() {
    let mut session = Session::new();
    session.send(MIC, assemblyai_frame(&aai(0, "yes", true)));
    session.send(MIC, assemblyai_frame(&aai(1, "yes", true)));
    assert_eq!(
        rows(&session.finish()),
        vec![(MIC, "yes", true), (MIC, "yes", true)]
    );
}

#[test]
fn a_replayed_keyed_final_is_one_row() {
    let mut session = Session::new();
    session.send(SYSTEM, deepgram_frame(&dg(1.5, "hello", true)));
    session.send(SYSTEM, deepgram_frame(&dg(1.5, "hello", true)));
    assert_eq!(rows(&session.finish()), vec![(SYSTEM, "hello", true)]);
}

#[test]
fn deltas_keep_their_whitespace_and_a_whitespace_delta_inside_an_item_is_kept() {
    let mut session = Session::new();
    session.send(MIC, openai_frame(&oa_delta("item_1", "Hello")));
    session.send(MIC, openai_frame(&oa_delta("item_1", " ")));
    session.send(MIC, openai_frame(&oa_delta("item_1", "there")));
    // A whitespace delta for an item nobody has spoken in is ignored.
    session.send(MIC, openai_frame(&oa_delta("item_2", " ")));
    assert_eq!(rows(&session.finish()), vec![(MIC, "Hello there", false)]);
    // The whitespace delta was not forwarded live, as before.
    assert_eq!(session.live().len(), 2);
}

#[test]
fn late_partials_are_ignored_and_a_repeated_final_replaces_in_place() {
    let mut session = Session::new();
    session.send(MIC, assemblyai_frame(&aai(0, "hel", false)));
    session.send(MIC, assemblyai_frame(&aai(0, "hello", true)));
    session.send(MIC, assemblyai_frame(&aai(0, "hello wor", false)));
    // AssemblyAI's formatted turn: a second final for the same turn.
    session.send(MIC, assemblyai_frame(&aai(0, "Hello.", true)));
    session.send(MIC, assemblyai_frame(&aai(1, "bye", false)));
    session.send(MIC, assemblyai_frame(&aai(1, "", true)));
    assert_eq!(
        rows(&session.finish()),
        vec![(MIC, "Hello.", true), (MIC, "bye", true)],
        "an empty final settles the turn with the last text heard"
    );
}

#[test]
fn unfinished_speech_survives_once() {
    let mut session = Session::new();
    session.send(SYSTEM, deepgram_frame(&dg(2.0, "half a", false)));
    session.send(SYSTEM, deepgram_frame(&dg(2.0, "half a sentence", false)));
    assert_eq!(
        rows(&session.finish()),
        vec![(SYSTEM, "half a sentence", false)]
    );
    assert!(
        session.finish().events.is_empty(),
        "drained once: a second finish finds nothing"
    );
}

#[test]
fn a_rotation_that_reuses_item_ids_keeps_both_utterances() {
    let mut session = Session::new();
    session.send(MIC, openai_frame(&oa_done("item_1", "before the rotation")));
    session.rotate(MIC);
    session.send(MIC, openai_frame(&oa_done("item_1", "after it")));
    assert_eq!(
        rows(&session.finish()),
        vec![(MIC, "before the rotation", true), (MIC, "after it", true)]
    );
}

/* ---------------------------------------------------------- empty frames */

#[test]
fn speech_then_an_empty_preview_then_a_disconnect_keeps_the_speech() {
    let mut session = Session::new();
    session.send(MIC, assemblyai_frame(&aai(0, "hello", false)));
    session.send(MIC, assemblyai_frame(&aai(0, "", false)));
    session.send(SYSTEM, deepgram_frame(&dg(0.5, "over there", false)));
    session.send(SYSTEM, deepgram_frame(&dg(0.5, "  ", false)));
    assert_eq!(
        rows(&session.finish()),
        vec![(MIC, "hello", false), (SYSTEM, "over there", false)]
    );
}

#[test]
fn silence_consumes_nothing() {
    let mut session = Session::new();
    for start in [0.0, 1.0, 2.0] {
        session.send(SYSTEM, deepgram_frame(&dg(start, "", false)));
        session.send(SYSTEM, deepgram_frame(&dg(start, " ", true)));
    }
    session.send(MIC, assemblyai_frame(&aai(0, "", false)));
    assert_eq!(session.room(), MAX_TRANSCRIPT_BYTES);
    assert_eq!(session.store.lock().events, 0);
    let finished = session.finish();
    assert!(finished.events.is_empty());
    assert_eq!(finished.gaps, 0);
    assert!(session.live().is_empty());
}

/* -------------------------------------------------------- missing identity */

#[test]
fn each_parser_reports_no_identity_when_the_frame_carries_none() {
    let openai_bare = json!({
        "type": "conversation.item.input_audio_transcription.completed", "transcript": "hi",
    })
    .to_string();
    assert_eq!(openai_frame(&openai_bare).key, None);
    let assemblyai_bare =
        json!({"type": "Turn", "transcript": "hi", "end_of_turn": true}).to_string();
    assert_eq!(assemblyai_frame(&assemblyai_bare).key, None);
    let deepgram_bare = json!({
        "type": "Results", "is_final": true, "channel": {"alternatives": [{"transcript": "hi"}]},
    })
    .to_string();
    assert_eq!(deepgram_frame(&deepgram_bare).key, None);
}

/// One provider's case: `(keyed wire, anonymous wire, frame parser)`.
type ProviderCase = (String, String, fn(&str) -> Frame);

/// For each provider: a keyed final and an anonymous one on the same capture.
fn per_provider() -> Vec<ProviderCase> {
    vec![
        (
            oa_done("item_1", "kept"),
            json!({"type": "conversation.item.input_audio_transcription.completed", "transcript": "anonymous"}).to_string(),
            openai_frame,
        ),
        (
            aai(0, "kept", true),
            json!({"type": "Turn", "transcript": "anonymous", "end_of_turn": true}).to_string(),
            assemblyai_frame,
        ),
        (
            dg(0.0, "kept", true),
            json!({"type": "Results", "is_final": true, "channel": {"alternatives": [{"transcript": "anonymous"}]}}).to_string(),
            deepgram_frame,
        ),
    ]
}

#[test]
fn on_an_identified_capture_anonymous_frames_are_forwarded_live_counted_and_not_retained() {
    for (keyed_wire, anonymous_wire, parse) in per_provider() {
        let mut session = Session::new();
        session.send(MIC, parse(&keyed_wire));
        let after_keyed = session.room();
        session.send(MIC, parse(&anonymous_wire));
        assert_eq!(
            session.room(),
            after_keyed,
            "{keyed_wire}: nothing retained"
        );

        let live: Vec<_> = session.live().into_iter().map(|e| e.text).collect();
        assert_eq!(live, vec!["kept", "anonymous"], "{keyed_wire}");
        let counts = session.counts(MIC);
        assert_eq!(counts.anonymous, 1);
        assert_eq!(counts.anonymous_with_text, 1);

        let finished = session.finish();
        assert_eq!(rows(&finished), vec![(MIC, "kept", true)], "{keyed_wire}");
        assert_eq!(finished.gaps, 1, "{keyed_wire}: the anonymous stretch");
    }
}

#[test]
fn a_capture_with_no_identities_at_all_keeps_its_finals_and_its_unfinished_text() {
    // Review finding X-R19. Losing it all would end a meeting with no typed
    // notes and a failed whole pass as `NothingTranscribed`.
    let mut session = Session::new();
    for wire in [
        json!({"type": "conversation.item.input_audio_transcription.delta", "delta": "On"}),
        json!({"type": "conversation.item.input_audio_transcription.delta", "delta": "e."}),
        json!({"type": "conversation.item.input_audio_transcription.completed", "transcript": "One."}),
        json!({"type": "conversation.item.input_audio_transcription.delta", "delta": "Tw"}),
    ] {
        session.send(MIC, openai_frame(&wire.to_string()));
    }
    for wire in [
        json!({"type": "Turn", "transcript": "thr", "end_of_turn": false}),
        json!({"type": "Turn", "transcript": "three", "end_of_turn": false}),
        json!({"type": "Turn", "transcript": "Three.", "end_of_turn": true}),
        json!({"type": "Turn", "transcript": "fo", "end_of_turn": false}),
    ] {
        session.send(SYSTEM, assemblyai_frame(&wire.to_string()));
    }
    let finished = session.finish();
    assert_eq!(
        rows(&finished),
        vec![
            (MIC, "One.", true),
            (MIC, "Tw", false),
            (SYSTEM, "Three.", true),
            (SYSTEM, "fo", false),
        ]
    );
    assert_eq!(finished.gaps, 0, "nothing on these captures went unsaved");
}

#[test]
fn a_capture_that_shows_identities_later_releases_its_anonymous_text_and_counts_it() {
    let mut session = Session::new();
    session.send(SYSTEM, deepgram_frame(&json!({
        "type": "Results", "is_final": true, "channel": {"alternatives": [{"transcript": "early"}]},
    }).to_string()));
    session.send(SYSTEM, deepgram_frame(&dg(4.0, "keyed", true)));
    let finished = session.finish();
    assert_eq!(rows(&finished), vec![(SYSTEM, "keyed", true)]);
    assert_eq!(finished.gaps, 1);
}

#[test]
fn a_released_anonymous_entry_is_refunded() {
    let session = Session::new();
    session
        .store
        .apply(MIC, 1, anonymous("early words", Revision::SetFinal), 0.0);
    session
        .store
        .apply(MIC, 1, keyed("k", "late", Revision::SetFinal), 1.0);
    let store = session.store.lock();
    assert_eq!(store.bytes, "late".len() + "k".len());
    assert_eq!(store.events, 1);
}

#[test]
fn an_over_length_key_counts_as_none() {
    let session = Session::new();
    let longest = "k".repeat(MAX_KEY_BYTES);
    let too_long = "k".repeat(MAX_KEY_BYTES + 1);
    session
        .store
        .apply(MIC, 1, keyed(&longest, "keyed", Revision::SetFinal), 0.0);
    session.store.apply(
        MIC,
        1,
        keyed(&too_long, "anonymous", Revision::SetFinal),
        1.0,
    );
    let finished = session.store.finish();
    assert_eq!(rows(&finished), vec![(MIC, "keyed", true)]);
    assert_eq!(
        finished.gaps, 1,
        "an anonymous stretch on an identified capture"
    );
}

#[test]
fn a_closed_live_receiver_does_not_stop_the_transcript_being_kept() {
    let mut session = Session::new();
    session.live = None;
    session.send(MIC, assemblyai_frame(&aai(0, "still kept", true)));
    assert_eq!(rows(&session.finish()), vec![(MIC, "still kept", true)]);
}

/* ------------------------------------------------------------------ gaps */

#[test]
fn a_live_only_refusal_is_not_a_gap() {
    let mut session = Session::new();
    let full = TranscriptEvent {
        text: "x".repeat(MAX_TRANSCRIPT_BYTES),
        is_final: true,
        timestamp: 0.0,
        speaker: None,
        source: MIC,
    };
    session.sink.send(full).unwrap();
    session.send(MIC, assemblyai_frame(&aai(0, "saved anyway", true)));
    assert_eq!(session.live().len(), 1, "there was no room");
    assert_eq!(session.counts(MIC).live_refusals, 1);
    let finished = session.finish();
    assert_eq!(rows(&finished), vec![(MIC, "saved anyway", true)]);
    assert_eq!(finished.gaps, 0);
}

#[test]
fn a_preview_refused_for_size_then_a_final_that_fits_is_no_gap() {
    let mut session = Session::new();
    leave_room(&session, 40);
    session.send(MIC, keyed("k", "short", Revision::ReplacePreview));
    session.send(
        MIC,
        keyed("k", &"long ".repeat(20), Revision::ReplacePreview),
    );
    session.send(MIC, keyed("k", "final", Revision::SetFinal));
    let finished = session.finish();
    assert_eq!(spoken(&finished), vec![(MIC, "final", true)]);
    assert_eq!(finished.gaps, 0);
}

#[test]
fn a_refused_revision_nothing_superseded_is_one_gap() {
    let mut session = Session::new();
    leave_room(&session, 40);
    session.send(MIC, keyed("k", "short", Revision::ReplacePreview));
    session.send(
        MIC,
        keyed("k", &"long ".repeat(20), Revision::ReplacePreview),
    );
    let finished = session.finish();
    assert_eq!(spoken(&finished), vec![(MIC, "short", false)]);
    assert_eq!(finished.gaps, 1);
}

#[test]
fn a_refused_new_key_is_one_gap() {
    let mut session = Session::new();
    leave_room(&session, 10);
    session.send(
        SYSTEM,
        keyed("j", &"long ".repeat(20), Revision::ReplacePreview),
    );
    let finished = session.finish();
    assert!(spoken(&finished).is_empty());
    assert_eq!(finished.gaps, 1);
}

#[test]
fn a_refused_new_key_is_resolved_by_its_own_final_and_by_no_other() {
    // Review finding X-R20: both histories, checked on the finished transcript.
    let mut recovered = Session::new();
    leave_room(&recovered, 20);
    recovered.send(
        MIC,
        keyed("k", &"long ".repeat(20), Revision::ReplacePreview),
    );
    recovered.send(MIC, keyed("k", "short", Revision::SetFinal));
    let finished = recovered.finish();
    assert_eq!(spoken(&finished), vec![(MIC, "short", true)]);
    assert_eq!(finished.gaps, 0, "nothing is missing");

    let mut lost = Session::new();
    leave_room(&lost, 20);
    lost.send(
        MIC,
        keyed("j", &"long ".repeat(20), Revision::ReplacePreview),
    );
    lost.send(MIC, keyed("k", "short", Revision::SetFinal));
    let finished = lost.finish();
    assert_eq!(spoken(&finished), vec![(MIC, "short", true)]);
    assert_eq!(finished.gaps, 1, "J is missing");
}

#[test]
fn a_refused_delta_is_resolved_only_by_a_final() {
    let mut session = Session::new();
    leave_room(&session, 30);
    session.send(
        MIC,
        keyed("item", &"word ".repeat(10), Revision::AppendDelta),
    );
    session.send(MIC, keyed("item", "tail", Revision::AppendDelta));
    let pending = session.store.finish();
    assert_eq!(spoken(&pending), vec![(MIC, "tail", false)]);
    assert_eq!(
        pending.gaps, 1,
        "the refused words are missing from the start"
    );

    let mut session = Session::new();
    leave_room(&session, 30);
    session.send(
        MIC,
        keyed("item", &"word ".repeat(10), Revision::AppendDelta),
    );
    session.send(MIC, keyed("item", "tail", Revision::AppendDelta));
    session.send(MIC, keyed("item", "whole", Revision::SetFinal));
    let settled = session.finish();
    assert_eq!(spoken(&settled), vec![(MIC, "whole", true)]);
    assert_eq!(settled.gaps, 0);
}

#[test]
fn past_the_remembered_bound_a_refused_new_key_counts_even_if_its_final_fits() {
    let mut session = Session::new();
    session.send(
        MIC,
        keyed("big", &"x".repeat(1_000), Revision::ReplacePreview),
    );
    leave_room(&session, 0);
    for n in 0..=REFUSED_KEYS_REMEMBERED {
        session.send(
            MIC,
            keyed(&format!("k{n}"), "words", Revision::ReplacePreview),
        );
    }
    // Make room, which ends the stretch, then let every final fit.
    session.send(MIC, keyed("big", "x", Revision::ReplacePreview));
    for n in 0..=REFUSED_KEYS_REMEMBERED {
        session.send(MIC, keyed(&format!("k{n}"), "fits", Revision::SetFinal));
    }
    let finished = session.finish();
    assert_eq!(
        finished.gaps, 1,
        "the one stretch whose last refusal could not be remembered: a possible loss"
    );
}

#[test]
fn each_stretch_of_anonymous_text_is_one_gap() {
    let mut session = Session::new();
    session.send(MIC, keyed("a", "one", Revision::SetFinal));
    session.send(MIC, anonymous("lost", Revision::ReplacePreview));
    session.send(MIC, anonymous("lost too", Revision::SetFinal));
    session.send(MIC, keyed("b", "two", Revision::SetFinal));
    session.send(MIC, anonymous("lost again", Revision::SetFinal));
    let finished = session.finish();
    assert_eq!(
        rows(&finished),
        vec![(MIC, "one", true), (MIC, "two", true)]
    );
    assert_eq!(finished.gaps, 2);
}

#[test]
fn refusals_on_both_captures_at_once_are_one_stretch_each() {
    let mut session = Session::new();
    leave_room(&session, 0);
    for n in 0..3 {
        session.send(MIC, keyed(&format!("m{n}"), "words", Revision::SetFinal));
        session.send(SYSTEM, keyed(&format!("s{n}"), "words", Revision::SetFinal));
    }
    assert_eq!(session.finish().gaps, 2);
}

/* ---------------------------------------------------------------- budget */

#[test]
fn the_byte_ceiling_is_exact() {
    let session = Session::new();
    leave_room(&session, 0);
    assert_eq!(session.store.lock().bytes, MAX_TRANSCRIPT_BYTES);
    session
        .store
        .apply(MIC, 1, keyed("k", "", Revision::SetFinal), 0.0);
    session
        .store
        .apply(MIC, 1, keyed("k", "a", Revision::SetFinal), 0.0);
    assert_eq!(session.store.lock().bytes, MAX_TRANSCRIPT_BYTES);
    assert_eq!(session.store.finish().gaps, 1);
}

#[test]
fn the_slot_ceiling_is_exact() {
    let session = Session::new();
    for n in 0..MAX_TRANSCRIPT_EVENTS {
        session
            .store
            .apply(MIC, 1, keyed(&n.to_string(), "a", Revision::SetFinal), 0.0);
    }
    assert_eq!(session.store.lock().events, MAX_TRANSCRIPT_EVENTS);
    session
        .store
        .apply(MIC, 1, keyed("one more", "a", Revision::SetFinal), 0.0);
    // A revision of an existing slot needs no new one.
    session
        .store
        .apply(MIC, 1, keyed("0", "b", Revision::SetFinal), 0.0);
    let finished = session.store.finish();
    assert_eq!(finished.events.len(), MAX_TRANSCRIPT_EVENTS);
    assert_eq!(finished.events[0].text, "b");
    assert_eq!(finished.gaps, 1);
}

#[test]
fn speaker_and_key_bytes_are_charged_with_the_text() {
    let session = Session::new();
    leave_room(&session, 10);
    let with_speaker = |speaker: &str| Frame {
        speaker: Some(speaker.to_owned()),
        ..keyed("k1234", "abc", Revision::SetFinal)
    };
    session.store.apply(SYSTEM, 1, with_speaker("ABC"), 0.0);
    assert_eq!(session.room(), 10, "11 bytes do not fit in 10");
    session.store.apply(SYSTEM, 1, with_speaker("AB"), 0.0);
    assert_eq!(session.room(), 0, "3 + 2 + 5 bytes fit exactly");
}

#[test]
fn a_revision_refunds_the_old_charge_so_a_slot_can_shrink_and_grow_again() {
    let session = Session::new();
    leave_room(&session, 100);
    session.store.apply(
        MIC,
        1,
        keyed("k", &"a".repeat(90), Revision::ReplacePreview),
        0.0,
    );
    assert_eq!(session.room(), 9);
    session
        .store
        .apply(MIC, 1, keyed("k", "a", Revision::ReplacePreview), 0.0);
    assert_eq!(session.room(), 98);
    session.store.apply(
        MIC,
        1,
        keyed("j", &"b".repeat(50), Revision::ReplacePreview),
        0.0,
    );
    assert_eq!(session.room(), 47);
    session.store.apply(
        MIC,
        1,
        keyed("k", &"a".repeat(48), Revision::ReplacePreview),
        0.0,
    );
    assert_eq!(session.room(), 0);
    let store = session.store.lock();
    let shrunk = store
        .slots
        .iter()
        .find(|slot| slot.key.as_deref() == Some("k"));
    assert_eq!(shrunk.map(|slot| slot.text.len()), Some(48));
}

#[test]
fn a_refused_replacement_leaves_the_slot_and_the_counters_as_they_were() {
    let session = Session::new();
    leave_room(&session, 20);
    session
        .store
        .apply(MIC, 1, keyed("k", "short", Revision::ReplacePreview), 0.0);
    let (bytes, events) = {
        let store = session.store.lock();
        (store.bytes, store.events)
    };
    session.store.apply(
        MIC,
        1,
        keyed("k", &"long ".repeat(10), Revision::SetFinal),
        0.0,
    );
    let store = session.store.lock();
    assert_eq!((store.bytes, store.events), (bytes, events));
    let slot = store
        .slots
        .iter()
        .find(|slot| slot.key.as_deref() == Some("k"));
    assert_eq!(
        slot.map(|slot| (slot.text.as_str(), slot.finished)),
        Some(("short", false))
    );
}

#[test]
fn both_captures_contending_for_the_store_never_pass_a_ceiling() {
    let store = Arc::new(Utterances::default());
    let per_capture = MAX_TRANSCRIPT_EVENTS / 2 + 1_000;
    let workers: Vec<_> = [MIC, SYSTEM]
        .into_iter()
        .map(|source| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                for n in 0..per_capture {
                    store.apply(
                        source,
                        1,
                        keyed(&n.to_string(), "a", Revision::SetFinal),
                        0.0,
                    );
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let (events, bytes, refused) = {
        let store = store.lock();
        let refused = store.mic.counts.retained_refusals + store.system.counts.retained_refusals;
        (store.events, store.bytes, refused)
    };
    assert_eq!(events, MAX_TRANSCRIPT_EVENTS);
    let kept: usize = store.lock().slots.iter().map(Slot::cost).sum();
    assert_eq!(bytes, kept, "every slot's charge and nothing else");
    assert_eq!(refused as usize, 2 * per_capture - MAX_TRANSCRIPT_EVENTS);
}

#[test]
fn an_undrained_live_stream_stays_bounded_while_the_saved_note_keeps_the_final() {
    let mut session = Session::new();
    for _ in 0..MAX_TRANSCRIPT_EVENTS + 5 {
        session.send(MIC, assemblyai_frame(&aai(0, "same size", false)));
    }
    session.send(MIC, assemblyai_frame(&aai(0, "the final", true)));
    assert_eq!(
        session.live().len(),
        MAX_TRANSCRIPT_EVENTS,
        "the live stream stops at its own limit"
    );
    assert_eq!(session.counts(MIC).live_refusals, 6);

    // Taking what waited makes room, so the captions go on.
    session.send(MIC, assemblyai_frame(&aai(1, "the next", true)));
    let live: Vec<_> = session.live().into_iter().map(|e| e.text).collect();
    assert_eq!(live, ["the next"]);

    let finished = session.finish();
    assert_eq!(
        rows(&finished),
        vec![(MIC, "the final", true), (MIC, "the next", true)]
    );
    assert_eq!(finished.gaps, 0);
}

#[test]
fn a_long_meeting_never_runs_out_of_live_captions() {
    // One delta for each word is an estimate. Both captures count, and the
    // meeting window is sent each one as it comes.
    let mut session = Session::new();
    for item in 0..MAX_TRANSCRIPT_EVENTS / 10 {
        let word = openai_frame(&oa_delta(&format!("item_{item}"), " word"));
        for _ in 0..10 {
            for source in [MIC, SYSTEM] {
                session.send(source, word.clone());
                assert_eq!(session.live().len(), 1, "{source:?} in item {item}");
            }
        }
    }
    assert_eq!(session.counts(MIC).live_refusals, 0);
    assert_eq!(session.counts(SYSTEM).live_refusals, 0);
}

/* --------------------------------------------- sessions and the readers */

#[test]
fn every_cloud_reader_forwards_and_keeps_through_one_reader_per_socket() {
    for source in [
        include_str!("../openai_socket.rs"),
        include_str!("../assemblyai_socket.rs"),
        include_str!("../deepgram_socket.rs"),
    ] {
        // Frames are limited before decoding.
        assert!(source.contains("Some(websocket_config())"));
        // Every transcript frame goes through `Reader::receive`; no reader
        // forwards around it.
        assert!(source.contains("reader.receive("));
        assert!(!source.contains("sink.send(event"));
        // Each socket takes its own generation from the session's store.
        assert!(source.contains("generation: self.utterances.generation()"));
        // A fresh store belongs to a fresh session, and only `connect` makes
        // it: OpenAI's rotation keeps it.
        assert_eq!(
            source.matches("self.utterances = Arc::default();").count(),
            1
        );
        // Cancelling forgets what was kept.
        assert!(source.contains("self.utterances.clear()"));
    }
}

#[test]
fn a_cancelled_session_forgets_its_refusal_stretches() {
    let session = Session::new();
    leave_room(&session, 0);
    session
        .store
        .apply(MIC, 1, keyed("k", "refused", Revision::SetFinal), 0.0);
    session.store.clear();
    let finished = session.store.finish();
    assert!(finished.events.is_empty());
    assert_eq!(finished.gaps, 0);
}
