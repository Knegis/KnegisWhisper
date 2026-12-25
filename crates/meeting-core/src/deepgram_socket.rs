//! The socket half of the Deepgram Realtime client.
//!
//! [`crate::deepgram`] is the part with rules in it — the endpoint, the frame
//! grammar, what an incoming message means — and is covered by fixtures. This is
//! the plumbing, and it is thin on purpose because almost no test here can reach
//! it. The exceptions arrived with [`crate::fault`]: a fault can be recorded into
//! the session's own cell exactly as the reader task would, with no socket, no
//! key and no network, and `send_audio` and `finish` can then be asked what they
//! do about it.
//!
//! # Two sockets, one per capture
//!
//! Exactly [`crate::assemblyai_socket`]'s shape, for the same reason: the
//! microphone and the system output go to **separate sessions**, so
//! [`AudioSource`] on every transcript event stays a fact this client knows
//! rather than a guess. Deepgram's diarization — when the wire carries a label;
//! see [`crate::deepgram`]'s module documentation — says who *within* a stream,
//! never *which* stream, so it adds information on top of `source` rather than
//! replacing the need for two connections.
//!
//! # Keeping a quiet connection open
//!
//! Windows delivers no system audio while nothing plays, and a paused meeting
//! sends none at all. Deepgram closes a connection it has heard nothing on for
//! about 12 seconds, which ended the live captions of both sides (KNEG-716).
//! [`keep_alive`] therefore speaks on each socket whenever [`KEEP_ALIVE`] has
//! passed without audio.
//!
//! # No reconnect clock, and no rotation clock either
//!
//! `deepgram-realtime` declares `session_limit: None`, so there is nothing here
//! like [`crate::openai::SessionClock`] — a session runs until the meeting ends or
//! a socket fails on its own.
//!
//! It also declares `token_rotation: true`, and this struct still holds no clock
//! for it. That capability describes upstream minting short-lived temporary tokens
//! from its own hosted service and refreshing them mid-session; this application
//! mints nothing, so [`crate::deepgram::token`] resolves the user's own stored key
//! once, at the moment each socket opens, and nothing here schedules a re-read.
//! [`DeepgramRealtime`]'s fields below are exactly the two capture connections and
//! the bookkeeping every other client here also carries — there is deliberately no
//! third field for a rotation deadline, and the test at the bottom of this file
//! checks that this struct's own description of itself does not mention one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt as _, StreamExt as _};
use kw_security::CredentialStore;
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::Message;

use crate::capabilities::MeetingProviderCapabilities;
use crate::deepgram::{self, Incoming, AUTH_HEADER, AUTH_SCHEME, PROVIDER_ID, PURPOSE};
use crate::fault::{close_reason, socket_error, SessionFault};
use crate::transcript_budget::{websocket_config, TranscriptBudget};
use crate::utterances::{Reader, Utterances};
use crate::{
    AudioChunk, AudioSource, MeetingError, MeetingProviderConfig, MeetingTranscript,
    MeetingTranscriptionProvider, TranscriptEvent,
};

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type Sink = futures::stream::SplitSink<Socket, Message>;

/// One provider session: two sockets, and everything read from them.
pub struct DeepgramRealtime {
    credentials: Arc<dyn CredentialStore>,
    config: Option<MeetingProviderConfig>,
    /// Set once in `connect`, from `deepgram::prepare`. Carried rather than
    /// re-looked-up so `open` never has to unwrap a lookup that could not
    /// fail in practice but is not provably infallible to the compiler.
    caps: Option<&'static MeetingProviderCapabilities>,
    /// One connection per capture. `None` until `connect`.
    mic: Option<Connection>,
    system: Option<Connection>,
    /// One best text per utterance from both sockets. See
    /// [`crate::utterances`].
    utterances: Arc<Utterances>,
    /// The live stream's own limit.
    budget: Arc<TranscriptBudget>,
    /// Why the session is over, if it is. One cell for both sockets — see
    /// [`SessionFault`]. Neither a socket nor a clock; see
    /// `no_rotation_timer_exists_on_this_struct` at the bottom of this file.
    fault: SessionFault,
    live: Option<mpsc::UnboundedSender<TranscriptEvent>>,
    started: Option<Instant>,
    paused: bool,
}

/// How long a socket goes without audio before [`keep_alive`] speaks on it.
const KEEP_ALIVE: Duration = Duration::from_secs(4);

/// The sending half of a socket, and when it was last used.
struct Outgoing<S> {
    sink: S,
    spoke: tokio::time::Instant,
}

impl<S: futures::Sink<Message> + Unpin> Outgoing<S> {
    fn new(sink: S) -> Self {
        Self {
            sink,
            spoke: tokio::time::Instant::now(),
        }
    }

    async fn send(&mut self, message: Message) -> Result<(), S::Error> {
        self.sink.send(message).await?;
        self.spoke = tokio::time::Instant::now();
        Ok(())
    }
}

/// Say something whenever nothing has been sent for [`KEEP_ALIVE`], until the
/// socket fails. The reader reports why it did.
async fn keep_alive<S: futures::Sink<Message> + Unpin>(outgoing: Arc<Mutex<Outgoing<S>>>) {
    loop {
        let due = {
            let mut outgoing = outgoing.lock().await;
            if outgoing.spoke.elapsed() >= KEEP_ALIVE {
                let message = Message::Text(deepgram::keep_alive().to_string());
                if outgoing.send(message).await.is_err() {
                    return;
                }
            }
            outgoing.spoke + KEEP_ALIVE
        };
        tokio::time::sleep_until(due).await;
    }
}

/// One open socket, the task reading it and the one keeping it open.
struct Connection {
    outgoing: Arc<Mutex<Outgoing<Sink>>>,
    reader: tokio::task::JoinHandle<()>,
    keeper: tokio::task::JoinHandle<()>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // A dropped JoinHandle detaches its task, which still owns the socket's
        // read half. This also covers aborted connects and timed-out cleanup.
        self.reader.abort();
        self.keeper.abort();
    }
}

impl Connection {
    /// Close the socket and stop its reader.
    async fn close(self) {
        self.keeper.abort();
        let mut outgoing = self.outgoing.lock().await;
        // The graceful termination message first, then the close frame -- see
        // `deepgram::terminate`'s doc comment on why sending it costs nothing
        // even if the server does not recognise it.
        let _ = outgoing
            .send(Message::Text(deepgram::terminate().to_string()))
            .await;
        let _ = outgoing.send(Message::Close(None)).await;
        let _ = outgoing.sink.close().await;
        self.reader.abort();
    }
}

impl std::fmt::Debug for DeepgramRealtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramRealtime")
            .field("mic", &self.mic.is_some())
            .field("system", &self.system.is_some())
            .finish_non_exhaustive()
    }
}

impl DeepgramRealtime {
    #[must_use]
    pub fn new(credentials: Arc<dyn CredentialStore>) -> Self {
        Self {
            credentials,
            config: None,
            caps: None,
            mic: None,
            system: None,
            utterances: Arc::default(),
            budget: Arc::new(TranscriptBudget::default()),
            fault: SessionFault::new(),
            live: None,
            started: None,
            paused: false,
        }
    }

    /// Deliver each event as it arrives, as well as keeping it.
    #[must_use]
    pub fn with_live_events(mut self, sink: mpsc::UnboundedSender<TranscriptEvent>) -> Self {
        self.live = Some(sink);
        self
    }

    /// Open one socket for `source`.
    async fn open(&self, source: AudioSource) -> Result<Connection, MeetingError> {
        let config = self
            .config
            .as_ref()
            .ok_or_else(|| MeetingError::Disconnected {
                provider: PROVIDER_ID.to_owned(),
                detail: "no session configuration".to_owned(),
            })?;
        let caps = self.caps.ok_or_else(|| MeetingError::Disconnected {
            provider: PROVIDER_ID.to_owned(),
            detail: "no session configuration".to_owned(),
        })?;

        let endpoint = deepgram::endpoint_with_model(
            config.sample_rate,
            config.language.as_deref(),
            &config.keyterms,
            caps,
            config.model.as_deref(),
        )?;

        // Through the boundary, every time a socket is opened -- not once at
        // startup. A blocked host must not become reachable by reconnecting.
        let url = kw_network_policy::validate_websocket(&endpoint, PURPOSE).map_err(|err| {
            MeetingError::Rejected {
                provider: PROVIDER_ID.to_owned(),
                detail: err.to_string(),
            }
        })?;

        // Resolved last, immediately before the handshake -- see
        // `deepgram::token`'s doc comment. `token_rotation: true` describes
        // upstream's minted temporary tokens; this resolves the user's own
        // stored key once per socket, with no refresh scheduled.
        let secret = deepgram::token(&self.credentials, config.key_ref.as_ref())?;

        let mut request =
            url.as_str()
                .into_client_request()
                .map_err(|err| MeetingError::Rejected {
                    provider: PROVIDER_ID.to_owned(),
                    detail: err.to_string(),
                })?;
        {
            let headers = request.headers_mut();
            // `expose` at the last possible moment, formatted directly into
            // the value handed to `.parse()` with no intermediate `let`
            // binding that could hold the exposed secret a moment longer
            // than necessary. Nothing above this line holds it at all.
            headers.insert(
                AUTH_HEADER,
                format!("{AUTH_SCHEME} {}", secret.expose())
                    .parse()
                    .map_err(|_| MeetingError::Rejected {
                        provider: PROVIDER_ID.to_owned(),
                        detail: "the stored credential is not a valid header value".to_owned(),
                    })?,
            );
        }

        let (socket, _) =
            tokio_tungstenite::connect_async_with_config(request, Some(websocket_config()), false)
                .await
                .map_err(|err| MeetingError::Rejected {
                    provider: PROVIDER_ID.to_owned(),
                    detail: socket_error(&err),
                })?;

        let (sink, stream) = socket.split();

        // No configuration is sent after the handshake: every piece of it
        // travelled in the query string. See `deepgram::endpoint`'s doc
        // comment.
        let reader = tokio::spawn(read(
            stream,
            Reader {
                source,
                generation: self.utterances.generation(),
                budget: Arc::clone(&self.budget),
                store: Arc::clone(&self.utterances),
                live: self.live.clone(),
            },
            self.started.unwrap_or_else(Instant::now),
            self.fault.clone(),
        ));

        let outgoing = Arc::new(Mutex::new(Outgoing::new(sink)));
        let keeper = tokio::spawn(keep_alive(Arc::clone(&outgoing)));
        Ok(Connection {
            outgoing,
            reader,
            keeper,
        })
    }

    fn connection(&mut self, source: AudioSource) -> Option<&mut Connection> {
        match source {
            AudioSource::Mic => self.mic.as_mut(),
            AudioSource::System => self.system.as_mut(),
        }
    }
}

/// Read one socket until it closes.
async fn read(
    mut stream: futures::stream::SplitStream<Socket>,
    reader: Reader,
    started: Instant,
    fault: SessionFault,
) {
    let source = reader.source;
    // Whether this socket has ever produced a frame this client could parse.
    // Only this loop knows it, and `fault::ends_the_session` needs it to tell
    // garbage-where-a-handshake-belonged from a keepalive nobody recognises.
    let mut understood = false;

    while let Some(frame) = stream.next().await {
        let text = match frame {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(frame)) => {
                let code = frame.as_ref().map(|f| u16::from(f.code));
                let said = close_reason(code);
                tracing::warn!(?source, %said, "the transcription socket was closed");
                fault.closed(source, code);
                return;
            }
            // Ping, pong and binary. tungstenite answers pings itself.
            Ok(_) => continue,
            Err(_) => {
                tracing::warn!(?source, "the transcription socket failed");
                fault.transport(source, "the transcription socket failed");
                return;
            }
        };

        let incoming = deepgram::interpret(&text);
        if !matches!(incoming, Incoming::Unreadable { .. }) {
            // Parsed, whatever it turned out to mean -- a transcript, a
            // readiness event, an error frame, even an event this client does
            // not act on. From here on, a frame that will not parse is a
            // keepalive this parser does not know rather than a wire it cannot
            // read at all, and the two get different answers.
            understood = true;
        }

        match incoming {
            // An empty transcript, which is most frames while nobody is
            // speaking, too: the reader forwards only text live, and an empty
            // frame never takes a slot or changes a segment's text.
            Incoming::Transcript {
                text,
                is_final,
                speaker,
                key,
            } => reader.receive(
                deepgram::frame(text, is_final, speaker, key),
                started.elapsed().as_secs_f64(),
            ),
            Incoming::Ready => {}
            Incoming::Failed { .. } => {
                // Recorded, not only logged. Until 2026-08-31 this arm *was*
                // the defect: the warning went to a log nobody in the room can
                // see and `send_audio` carried on succeeding, so a provider
                // that rejected the session and kept the socket open produced
                // a meeting that "completed successfully" holding nothing.
                //
                // This client has never been run against a live provider and no
                // key for it exists on any machine this project has touched, so
                // the wiring below is verified by the tests at the bottom of
                // this file and the behaviour against a real provider error is
                // not verified at all.
                tracing::warn!(?source, "the provider reported an error");
                fault.reported(source);
                // Reading continues even though the session is over: a provider
                // often follows an error frame with a close frame, and seeing
                // the whole sequence in the log is what made the five OpenAI
                // faults of 2026-08-28 diagnosable one at a time. First-wins
                // keeps the better sentence whatever follows.
            }
            Incoming::Unreadable { .. } => {
                if fault.unreadable(source, understood) {
                    tracing::warn!(
                        ?source,
                        "the provider's first frame could not be read -- ending the session"
                    );
                    // Unlike the arm above, this one stops: by definition
                    // nothing this socket sends can be read, so there is
                    // nothing to stay for.
                    return;
                }
                // A frame this parser does not recognise on a socket that has
                // been speaking its language. Worth seeing; not worth ending a
                // working meeting over -- see `fault::ends_the_session`.
                tracing::warn!(?source, "a frame from the provider could not be read");
            }
            Incoming::Other { .. } => {
                tracing::trace!(?source, "an event this client does not act on");
            }
        }
    }
}

#[async_trait::async_trait]
impl MeetingTranscriptionProvider for DeepgramRealtime {
    async fn connect(&mut self, config: MeetingProviderConfig) -> Result<(), MeetingError> {
        let caps = deepgram::prepare(&config)?;

        self.caps = Some(caps);
        self.config = Some(config);
        self.started = Some(Instant::now());
        // A fresh cell per session. `SessionFault` cannot be cleared -- an
        // `OnceLock` behind an `Arc` has no way to be unset -- so a second
        // meeting on a reused provider gets its own rather than inheriting the
        // first one's verdict.
        self.fault = SessionFault::new();
        self.utterances = Arc::default();
        self.budget = Arc::new(TranscriptBudget::default());

        // Both, before returning. A session with only the microphone open
        // would transcribe half the meeting and report success.
        self.mic = Some(self.open(AudioSource::Mic).await?);
        self.system = Some(self.open(AudioSource::System).await?);
        self.paused = false;
        Ok(())
    }

    async fn send_audio(&mut self, chunk: AudioChunk) -> Result<(), MeetingError> {
        // First: before `paused`, and before the connection lookup. A provider
        // that reported an error and kept the socket open produces a
        // *successful* send, so nothing about the send itself can be asked --
        // this is the check that was missing, and its absence is why a rejected
        // session-config frame let a meeting finish looking successful. Being
        // first is also what makes it testable with no socket.
        if let Some(fault) = self.fault.take() {
            return Err(fault.into_error(PROVIDER_ID));
        }

        if self.paused {
            // Discarded, which is what pausing a recording means. Buffering
            // would make "pause" mean "delay". A session already dead is
            // reported above rather than paused into silence.
            return Ok(());
        }

        let source = chunk.source;
        let connection = self
            .connection(source)
            .ok_or_else(|| MeetingError::Disconnected {
                provider: PROVIDER_ID.to_owned(),
                detail: "the session is not open".to_owned(),
            })?;

        // Raw bytes as a binary frame, not JSON-plus-base64 -- see
        // `deepgram::frame_bytes`'s doc comment.
        connection
            .outgoing
            .lock()
            .await
            .send(Message::Binary(chunk.pcm))
            .await
            .map_err(|err| MeetingError::Disconnected {
                provider: PROVIDER_ID.to_owned(),
                detail: socket_error(&err),
            })
    }

    async fn pause(&mut self) -> Result<(), MeetingError> {
        // The sockets stay open. Tearing them down and rebuilding would lose
        // the session's context, which is the whole reason `pause` exists
        // separately from `finish`.
        self.paused = true;
        Ok(())
    }

    async fn resume(&mut self) -> Result<(), MeetingError> {
        self.paused = false;
        Ok(())
    }

    async fn finish(&mut self) -> Result<MeetingTranscript, MeetingError> {
        // Read before the sockets are closed, so a fault that arrived after the
        // last audio chunk is reported rather than lost to this client's own
        // close frame.
        let fault = self.fault.take();

        for connection in [self.mic.take(), self.system.take()].into_iter().flatten() {
            connection.close().await;
        }

        if let Some(fault) = fault {
            // Rather than an empty transcript. An empty one becomes
            // `MeetingOutcome::NothingTranscribed`, which is the sentence a
            // quiet room gets; a provider that said something was wrong must
            // not reach the screen as silence.
            return Err(fault.into_error(PROVIDER_ID));
        }

        Ok(self.take_retained())
    }

    fn take_retained(&mut self) -> MeetingTranscript {
        let kept = self.utterances.finish();

        let duration = self
            .started
            .map_or(0.0, |started| started.elapsed().as_secs_f64());

        deepgram::transcript(kept.events, duration, kept.gaps)
    }

    async fn cancel(&mut self) -> Result<(), MeetingError> {
        for connection in [self.mic.take(), self.system.take()].into_iter().flatten() {
            connection.close().await;
        }
        self.utterances.clear();
        Ok(())
    }

    fn capabilities(&self) -> &'static MeetingProviderCapabilities {
        crate::capabilities::capabilities(PROVIDER_ID).unwrap_or(&FALLBACK)
    }
}

/// Never reached: `deepgram-realtime` is in [`crate::PROVIDERS`] and a test
/// says so. Present only because this workspace forbids unwrapping in library
/// code.
static FALLBACK: MeetingProviderCapabilities = MeetingProviderCapabilities {
    id: PROVIDER_ID,
    name: "Deepgram Realtime",
    audio_leaves_device: true,
    keyterms: crate::KeytermSupport::Supported {
        max: None,
        wire: crate::KeytermWire::RepeatedQueryParam,
    },
    session_limit: None,
    token_rotation: true,
    sample_rates: &[16_000, 24_000, 48_000],
    speaker_labels: true,
    partials: true,
    language_detection: true,
    reconnect: true,
    batch_fallback: true,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn store() -> Arc<dyn CredentialStore> {
        Arc::new(kw_security::MemoryCredentialStore::new())
    }

    fn config() -> MeetingProviderConfig {
        MeetingProviderConfig {
            provider: PROVIDER_ID.to_owned(),
            model: None,
            language: Some("en".to_owned()),
            keyterms: Vec::new(),
            key_ref: kw_security::KeyRef::new("deepgram"),
            sample_rate: 16_000,
        }
    }

    #[tokio::test]
    async fn a_missing_credential_is_refused_before_any_socket_is_opened() {
        // The order matters: a handshake attempted with no key would spend a
        // round trip only to fail, and would report a network failure rather
        // than a missing key.
        let mut provider = DeepgramRealtime::new(store());
        let err = provider.connect(config()).await.unwrap_err();
        assert!(
            matches!(err, MeetingError::MissingCredential { .. }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn the_wrong_sample_rate_is_refused_before_the_credential_is_read() {
        let mut provider = DeepgramRealtime::new(store());
        let mut cfg = config();
        cfg.sample_rate = 8_000;

        let err = provider.connect(cfg).await.unwrap_err();
        assert!(matches!(err, MeetingError::SampleRate { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn audio_before_connect_is_refused_rather_than_buffered() {
        let mut provider = DeepgramRealtime::new(store());
        let err = provider
            .send_audio(AudioChunk {
                pcm: vec![0; 64],
                source: AudioSource::Mic,
            })
            .await
            .unwrap_err();
        assert!(matches!(err, MeetingError::Disconnected { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn finishing_a_session_that_never_opened_returns_an_empty_transcript() {
        // Rather than an error. Nothing was said, and that is not a failure.
        let mut provider = DeepgramRealtime::new(store());
        let transcript = provider.finish().await.unwrap();
        assert!(transcript.events.is_empty());
        assert_eq!(transcript.reconnects, 0);
        assert_eq!(transcript.gaps, 0);
    }

    #[tokio::test]
    async fn a_reported_fault_fails_the_next_chunk_rather_than_being_swallowed() {
        // The first test in this file to reach past the guard clauses, and the
        // one this whole change exists for. No socket and no key: the fault goes
        // into the session's own cell exactly as the reader task would put it
        // there, and `send_audio` is asked what it does about it. Before
        // 2026-08-31 the answer was `Ok(())`, for as long as the meeting was
        // left running.
        //
        // What this verifies is the wiring, and only the wiring. No key for this
        // provider exists on any machine this project has touched, so how it
        // behaves against a real provider error is still unverified.
        let mut provider = DeepgramRealtime::new(store());
        provider.fault.reported(AudioSource::System);

        let err = provider
            .send_audio(AudioChunk {
                pcm: vec![0; 64],
                source: AudioSource::Mic,
            })
            .await
            .unwrap_err();
        match err {
            MeetingError::ProviderFault { provider, detail } => {
                assert_eq!(provider, PROVIDER_ID);
                assert!(detail.contains("provider reported an error"), "{detail}");
                assert!(
                    detail.contains("system audio"),
                    "one cell for both sockets, so the sentence has to say which: {detail}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_fault_arriving_after_the_last_chunk_is_not_lost_at_finish() {
        // A provider that says something is wrong between the final chunk and
        // Stop used to produce a successful, empty transcript -- and an empty
        // transcript becomes `MeetingOutcome::NothingTranscribed`, which is
        // exactly the sentence a quiet room gets.
        let mut provider = DeepgramRealtime::new(store());
        assert!(
            provider.fault.unreadable(AudioSource::Mic, false),
            "garbage where a session-accepted frame belonged ends the session"
        );

        let err = provider.finish().await.unwrap_err();
        match err {
            MeetingError::ProviderFault { detail, .. } => {
                assert!(detail.contains("could not be read"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// KNEG-716: nothing was sent while nothing played, and Deepgram closed
    /// the connection after about 12 seconds.
    #[tokio::test(start_paused = true)]
    async fn a_quiet_socket_is_kept_open_and_a_busy_one_is_left_alone() {
        let (sink, mut sent) = futures::channel::mpsc::unbounded::<Message>();
        let outgoing = Arc::new(Mutex::new(Outgoing::new(sink)));
        let keeper = tokio::spawn(keep_alive(Arc::clone(&outgoing)));
        let mut heard = move || {
            let mut heard = Vec::new();
            while let Ok(message) = sent.try_recv() {
                heard.push(message);
            }
            heard
        };

        // Audio every second: nothing to add.
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let audio = Message::Binary(vec![0; 4]);
            outgoing.lock().await.send(audio).await.unwrap();
        }
        assert!(heard().iter().all(Message::is_binary));

        // A minute of nothing: a text frame at least every five seconds.
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let said = heard();
            assert!(!said.is_empty());
            assert!(said
                .iter()
                .all(|m| *m == Message::Text(r#"{"type":"KeepAlive"}"#.to_owned())));
        }

        // A socket that is gone ends the task.
        drop(heard);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(keeper.is_finished());
    }

    #[test]
    fn the_declared_capabilities_are_the_tables() {
        let provider = DeepgramRealtime::new(store());
        assert_eq!(provider.capabilities().id, PROVIDER_ID);
        assert_eq!(
            provider.capabilities().sample_rates,
            &[16_000, 24_000, 48_000]
        );
        assert!(provider.capabilities().speaker_labels);
        assert!(
            provider.capabilities().token_rotation,
            "the table still names Deepgram's upstream rotation, even though this client does not implement it"
        );
    }

    #[test]
    fn no_rotation_timer_exists_on_this_struct() {
        // `token_rotation: true` in the capability table describes upstream
        // minting short-lived temporary tokens from its own hosted service
        // and refreshing them mid-session -- see the module documentation.
        // This client resolves the user's own stored key once per socket and
        // schedules no refresh, so there is deliberately no field here for a
        // rotation deadline the way `openai_socket::OpenAiRealtime` carries a
        // `clock: Option<SessionClock>` for its session cap.
        //
        // A string scan of `Debug`'s output is not a real tripwire for that:
        // this struct's `Debug` impl is hand-written from individual
        // `.field(...)` calls plus `finish_non_exhaustive()`, so it prints
        // only `mic` and `system` and would say nothing about a field added
        // anywhere else. `OpenAiRealtime` already demonstrates the failure
        // mode -- it holds a real `clock: Option<SessionClock>` field, and
        // its own `Debug` impl relabels it `"reconnects"`, so a scan for
        // "clock" against its rendered output finds nothing even though the
        // clock is right there.
        //
        // Destructuring the struct here instead, field by field with no `..`
        // rest pattern, is a compile-time tripwire rather than a runtime
        // string match: adding any field to `DeepgramRealtime` fails this to
        // compile until someone updates this pattern and states what the new
        // field is, which is what actually forces the "is this a rotation
        // clock?" question to be answered rather than merely hoped past.
        // `credentials`, `caps` and `utterances` are not asserted on -- their
        // values are not what this test is about -- but they still have to
        // be named for the pattern to be exhaustive, which is the point.
        //
        // Every field that does exist is either a socket, the pending
        // configuration, or plain bookkeeping. `started: Option<Instant>` is
        // the one field shaped like part of a clock, and it is not one: it
        // is a single instant recorded once, used only for
        // `elapsed().as_secs_f64()` event timestamps, with no paired
        // `Duration` limit the way `SessionClock` pairs `opened: Instant`
        // with `limit: Duration` to know when to act. A freshly constructed
        // provider has never connected, so every optional field below starts
        // empty and `paused` starts false.
        //
        // `fault: SessionFault` was added on 2026-08-31 and this tripwire is
        // what forced the question to be answered here. It is neither a socket
        // nor a clock: it holds one `Option<SocketFault>` in a `OnceLock`,
        // written once by whichever reader sees a fault first and read by
        // `send_audio` and `finish`. Nothing about it is time-based -- it has
        // no deadline, schedules nothing, and is never re-read on a timer --
        // so it does not make this struct's answer to "is there a rotation
        // clock here?" any less "no".
        let provider = DeepgramRealtime::new(store());
        let DeepgramRealtime {
            credentials: _,
            config,
            caps: _,
            mic,
            system,
            utterances: _,
            budget: _,
            fault,
            live,
            started,
            paused,
        } = provider;

        assert!(config.is_none());
        assert!(mic.is_none());
        assert!(system.is_none());
        assert!(live.is_none());
        assert!(
            fault.take().is_none(),
            "a provider that has never connected has nothing to have failed at"
        );
        assert!(
            started.is_none(),
            "session-start bookkeeping, not a rotation deadline -- see the comment above"
        );
        assert!(!paused);
    }
}
