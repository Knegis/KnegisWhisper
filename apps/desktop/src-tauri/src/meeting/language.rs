//! The saved preference is for the next meeting. An active language request
//! belongs to one session, one revision and a future audio boundary.
pub(super) mod checkpoint;
use super::{calendar_link, correction, Client, MeetingRuntime, MeetingShell, SessionPhase};
use kw_meeting_core::{
    feed,
    language::{Change, Timeline},
};
use serde::Serialize;
use std::sync::Arc;
use tauri::State;
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LiveLanguage {
    pub revision: u32,
    pub current: String,
    pub requested: Option<String>,
    pub since_seconds: f64,
    pub unavailable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
}

pub(super) struct Languages {
    timeline: Timeline,
    writer: Option<checkpoint::Writer>,
    local_model: Option<String>,
    limitation: Option<&'static str>,
}

fn limitation(client: Client, model: Option<&str>) -> Option<&'static str> {
    match client {
        Client::LocalWindow => match model {
            Some("tiny"|"base"|"small"|"medium"|"large"|"turbo") => None,
            Some(id) if id.starts_with("kb-whisper-") => Some("KB Whisper is tuned for Swedish. Use multilingual Whisper to switch languages live."),
            _ => Some("The current speech model could not be verified for live language changes."),
        },
        Client::LocalStreaming => Some("The local streaming model uses its own language settings for the whole meeting."),
        Client::OpenAiRealtime | Client::DeepgramRealtime | Client::AssemblyAi =>
            Some("This live connection keeps its original language. Changing it could interrupt captions."),
    }
}

impl Languages {
    pub(super) fn new(
        client: Client,
        model: Option<String>,
        initial: Option<String>,
        audio: &feed::Receiver,
        path: &std::path::Path,
        shell: Arc<dyn MeetingShell>,
    ) -> Self {
        let timeline = audio.languages(initial);
        let writer = model
            .as_ref()
            .filter(|id| limitation(client, Some(id)).is_none())
            .map(|id| checkpoint::Writer::start(path, id.clone(), timeline.clone(), shell));
        Self {
            limitation: limitation(client, model.as_deref()),
            local_model: model.filter(|_| client == Client::LocalWindow),
            timeline,
            writer,
        }
    }

    pub(super) fn status(&self, stopped: bool) -> LiveLanguage {
        let snapshot = self.timeline.snapshot();
        let unavailable = if stopped {
            Some("Live transcription stopped. The language can no longer be changed.")
        } else {
            self.limitation
        };
        #[allow(clippy::cast_precision_loss)]
        let since_seconds =
            snapshot.since as f64 / f64::from(kw_audio_core::wav::TARGET_SAMPLE_RATE);
        LiveLanguage {
            revision: snapshot.revision,
            current: snapshot.current,
            requested: if stopped {
                None
            } else {
                snapshot.requested.clone()
            },
            since_seconds,
            unavailable: unavailable.map(str::to_owned),
            warning: if stopped && snapshot.requested.is_some() {
                Some(
                    "The last language change was not confirmed. Check the saved transcript."
                        .into(),
                )
            } else if self
                .writer
                .as_ref()
                .is_some_and(|writer| writer.failed.load(std::sync::atomic::Ordering::Relaxed))
            {
                Some("Could not save the language changes for crash recovery. The recording continues.".into())
            } else {
                None
            },
        }
    }

    fn request(&self, revision: u32, language: &str) -> Result<(), String> {
        if let Some(reason) = self.limitation {
            return Err(reason.into());
        }
        let model = self
            .local_model
            .as_deref()
            .ok_or("Choose a multilingual Whisper model.")?;
        if !language.is_empty() && !correction::supports(model, language) {
            return Err("Choose a supported spoken language.".into());
        }
        self.timeline
            .request(revision, language)
            .map_err(str::to_owned)?;
        if let Some(writer) = &self.writer {
            writer.signal.send_replace(false);
        }
        Ok(())
    }

    pub(super) fn updates(&self) -> Option<tokio::sync::watch::Sender<bool>> {
        self.writer.as_ref().map(|writer| writer.signal.clone())
    }

    pub(super) async fn finish(self) -> (Option<String>, Vec<Change>, Option<String>) {
        if let Some(writer) = self.writer {
            writer.finish().await;
        }
        if self.local_model.is_none() {
            return (None, Vec::new(), None);
        }
        let (status, history) = self.timeline.recorded();
        (self.local_model, history, status.requested)
    }
}

pub(super) fn unconfirmed(requested: Option<&str>) -> Option<String> {
    requested.map(|_|"The last language change was not confirmed. The transcript uses the previous language for that part. Check it in Notes.".to_owned())
}

impl MeetingRuntime {
    pub(super) async fn change_language(
        &self,
        session_id: &str,
        revision: u32,
        language: &str,
    ) -> Result<LiveLanguage, String> {
        let lifecycle = self.lifecycle.lock().await;
        if lifecycle.phase() != SessionPhase::Recording {
            return Err("This meeting has ended.".into());
        }
        let held = self.live.lock().await;
        let live = held.as_ref().ok_or("This meeting has ended.")?;
        if calendar_link::session_id(&live.recording_path).as_deref() != Some(session_id) {
            return Err("A different meeting is now recording. Check its language.".into());
        }
        if live.transcript_failure.get().is_some()
            || live.pump.is_finished()
            || live.recorder_end.get().is_some()
        {
            return Err("Live transcription is no longer available.".into());
        }
        live.languages.request(revision, language)?;
        let status = live.languages.status(false);
        drop(held);
        drop(lifecycle);
        self.shell.plan_changed();
        Ok(status)
    }
}

#[tauri::command]
pub async fn meeting_change_language(
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: String,
    revision: u32,
    language: String,
) -> Result<LiveLanguage, String> {
    runtime
        .change_language(&session_id, revision, &language)
        .await
}

pub(super) fn describe(changes: &[Change], duration: f64) -> String {
    use std::fmt::Write as _;
    if changes.len() < 2 {
        return String::new();
    }
    let mut details = String::new();
    for change in changes {
        #[allow(clippy::cast_precision_loss)]
        let at = change.sample as f64 / f64::from(kw_audio_core::wav::TARGET_SAMPLE_RATE);
        if at >= duration {
            continue;
        }
        let seconds = change.sample / u64::from(kw_audio_core::wav::TARGET_SAMPLE_RATE);
        if details.is_empty() {
            details.push_str("Spoken languages");
        } else {
            details.push(',');
        }
        let code = if change.language.is_empty() {
            "automatic"
        } else {
            change.language.as_str()
        };
        let _ = write!(details, " {}:{:02} {code}", seconds / 60, seconds % 60);
    }
    details
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_known_multilingual_windowed_model_can_switch() {
        for client in [
            Client::LocalStreaming,
            Client::OpenAiRealtime,
            Client::AssemblyAi,
            Client::DeepgramRealtime,
        ] {
            assert!(limitation(client, Some("base")).is_some());
        }
        for model in [None, Some("kb-whisper-base"), Some("other")] {
            assert!(limitation(Client::LocalWindow, model).is_some());
        }
        assert!(limitation(Client::LocalWindow, Some("base")).is_none());
    }
}
