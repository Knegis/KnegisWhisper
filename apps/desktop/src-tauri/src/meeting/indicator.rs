//! Native and renderer witnesses for the recording indicator. No transcript
//! or typed text crosses this channel. A replacement webview gets a new nonce.
use crate::meeting_window::{self, LABEL};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::Duration;
use tauri::{AppHandle, Manager as _, Runtime, State, WebviewWindow};
use tokio::sync::oneshot;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Challenge {
    document_id: String,
    session_id: String,
    request_id: String,
}

struct Document {
    id: String,
    pending: Option<(Challenge, oneshot::Sender<()>)>,
    handoff: Option<(Challenge, oneshot::Sender<()>)>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            pending: None,
            handoff: None,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    current: Mutex<Document>,
    protected: AtomicBool,
}

fn trusted(label: &str) -> Result<(), String> {
    if label == LABEL {
        Ok(())
    } else {
        Err("Only the meeting window can acknowledge recording.".into())
    }
}

impl Panel {
    pub fn replace(&self) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Document::default();
    }

    pub fn protect(&self, active: bool) {
        self.protected.store(active, Ordering::Release);
        if !active {
            let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
            current.pending.take();
            current.handoff.take();
        }
    }

    pub fn protected(&self) -> bool {
        self.protected.load(Ordering::Acquire)
    }

    fn id(&self) -> String {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .id
            .clone()
    }

    pub(super) fn check(&self, label: &str, document_id: &str) -> Result<(), String> {
        trusted(label)?;
        if self.id() == document_id {
            Ok(())
        } else {
            Err("The meeting window was replaced.".into())
        }
    }

    fn request(&self, session: &str, notes: bool) -> (Challenge, oneshot::Receiver<()>) {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let challenge = Challenge {
            document_id: current.id.clone(),
            session_id: session.to_owned(),
            request_id: uuid::Uuid::new_v4().to_string(),
        };
        let (send, receive) = oneshot::channel();
        let slot = if notes {
            &mut current.handoff
        } else {
            &mut current.pending
        };
        *slot = Some((challenge.clone(), send));
        (challenge, receive)
    }

    fn acknowledge(&self, label: &str, challenge: &Challenge, notes: bool) -> Result<(), String> {
        trusted(label)?;
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let slot = if notes {
            &mut current.handoff
        } else {
            &mut current.pending
        };
        if self.protected() && slot.as_ref().is_some_and(|(active, _)| active == challenge) {
            if let Some((_, send)) = slot.take() {
                return send
                    .send(())
                    .map_err(|()| "The indicator request expired.".into());
            }
        }
        Err("Stale recording indicator.".into())
    }
}

#[tauri::command]
pub fn meeting_panel_register<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, Panel>,
) -> Result<String, String> {
    trusted(window.label())?;
    Ok(panel.id())
}

#[tauri::command]
pub fn meeting_indicator_ack<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, Panel>,
    document_id: String,
    session_id: String,
    request_id: String,
) -> Result<(), String> {
    panel.acknowledge(
        window.label(),
        &Challenge {
            document_id,
            session_id,
            request_id,
        },
        false,
    )
}

#[tauri::command]
pub fn meeting_notes_flush_ack<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, Panel>,
    document_id: String,
    session_id: String,
    request_id: String,
) -> Result<(), String> {
    panel.acknowledge(
        window.label(),
        &Challenge {
            document_id,
            session_id,
            request_id,
        },
        true,
    )
}

/// This handoff is bounded and starts after the device stop signal. The panel
/// acknowledges staging the last revision. Disk confirmation follows separately.
pub(super) async fn handoff(app: &AppHandle, session: &str) -> bool {
    let (challenge, reply) = app.state::<Panel>().request(session, true);
    if crate::window_ipc::deliver(app, LABEL, "meeting-notes-handoff", &challenge).is_err() {
        return false;
    }
    matches!(
        tokio::time::timeout(Duration::from_millis(450), reply).await,
        Ok(Ok(()))
    )
}

// Require the left side of the header, where the indicator and status text
// are painted, to fit on a single display. Negative monitor origins are valid.
fn header_visible(position: (i32, i32), size: (u32, u32), monitor: (i32, i32, u32, u32)) -> bool {
    let (x, y) = (i64::from(position.0), i64::from(position.1));
    let (left, top) = (i64::from(monitor.0), i64::from(monitor.1));
    size.0 >= 180
        && size.1 >= 40
        && x >= left
        && y >= top
        && x + 180 <= left + i64::from(monitor.2)
        && y + 40 <= top + i64::from(monitor.3)
}

fn visible(window: &WebviewWindow) -> bool {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return false;
    }
    let (Ok(at), Ok(size), Ok(monitors)) = (
        window.outer_position(),
        window.outer_size(),
        window.available_monitors(),
    ) else {
        return false;
    };
    monitors.iter().any(|monitor| {
        let origin = monitor.position();
        let screen = monitor.size();
        header_visible(
            (at.x, at.y),
            (size.width, size.height),
            (origin.x, origin.y, screen.width, screen.height),
        )
    })
}

/// The caller sets the deadline. Resend the same one-use request while the
/// newly created document subscribes and completes its first layout.
pub(super) async fn verify(app: &AppHandle, session: &str, restore: bool) -> Result<(), String> {
    let panel = app.state::<Panel>();
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None if restore => meeting_window::create(app)
            .map_err(|_| "Could not create the meeting window.".to_owned())?,
        None => return Err("The recording indicator is missing.".into()),
    };
    if restore && !visible(&window) {
        let _ = window.unminimize();
        let _ = meeting_window::apply_treatments(&window);
        meeting_window::show(app, meeting_window::Mode::Panel);
        meeting_window::set_activatable(app, true);
        if !visible(&window) {
            meeting_window::position(&window);
        }
    }
    if !visible(&window) {
        return Err("Show the meeting window before recording.".into());
    }
    loop {
        if !panel.protected() {
            return Err("The meeting has ended.".into());
        }
        let (challenge, mut reply) = panel.request(session, false);
        loop {
            crate::window_ipc::deliver(app, LABEL, "meeting-indicator-request", &challenge)
                .map_err(|_| "Could not contact the recording indicator.".to_owned())?;
            match tokio::time::timeout(Duration::from_millis(180), &mut reply).await {
                Err(_) if visible(&window) => continue,
                Ok(Ok(())) if visible(&window) && panel.protected() => {
                    return panel.check(window.label(), &challenge.document_id)
                }
                Ok(Err(_)) if restore && panel.id() != challenge.document_id => break,
                _ => return Err("The meeting indicator is no longer visible.".into()),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn screen_edges_and_negative_origins_are_checked() {
        let size = (440, 560);
        let monitor = (-1280, 0, 1280, 720);
        assert!(header_visible((-1280, 0), size, monitor));
        for position in [(-1290, 0), (-100, 0), (-800, -1), (-400, 700)] {
            assert!(!header_visible(position, size, monitor));
        }
    }

    #[tokio::test]
    async fn stale_or_duplicate_frames_cannot_grant_a_later_recording() {
        let panel = Panel::default();
        panel.protect(true);
        let (notes, ready) = panel.request("first", true);
        assert!(panel.acknowledge(LABEL, &notes, false).is_err());
        assert!(panel.acknowledge("main", &notes, true).is_err());
        panel.acknowledge(LABEL, &notes, true).unwrap();
        ready.await.unwrap();
        assert!(panel.acknowledge(LABEL, &notes, true).is_err());
        let (old, reply) = panel.request("first", false);
        assert!(panel.acknowledge("main", &old, false).is_err());
        let (fresh, ready) = panel.request("second", false);
        assert!(reply.await.is_err());
        assert!(panel.acknowledge(LABEL, &old, false).is_err());
        let mut stale = fresh.clone();
        stale.session_id = "first".into();
        assert!(panel.acknowledge(LABEL, &stale, false).is_err());
        panel.acknowledge(LABEL, &fresh, false).unwrap();
        ready.await.unwrap();
        assert!(panel.acknowledge(LABEL, &fresh, false).is_err());
        let (original, awaiting) = panel.request("second", false);
        panel.replace();
        assert!(awaiting.await.is_err());
        assert!(panel.acknowledge(LABEL, &original, false).is_err());
        assert!(panel.check(LABEL, &original.document_id).is_err());
        assert!(panel.protected());
        panel.protect(false);
        assert!(!panel.protected());
    }
}
