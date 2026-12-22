//! Native and renderer witnesses for the recording indicator. No transcript
//! or typed text crosses this channel. A replacement webview gets a new nonce.
use super::MeetingState;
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
    painted: Option<String>,
    // Session-scoped, so a native taskbar restore followed by another
    // minimize remains intentional. A visible panel still has to repaint.
    taskbar_session: Option<String>,
    pending: Option<(Challenge, oneshot::Sender<()>)>,
    handoff: Option<(Challenge, oneshot::Sender<()>)>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            painted: None,
            taskbar_session: None,
            pending: None,
            handoff: None,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    current: Mutex<Document>,
    protected: AtomicBool,
    recording: AtomicBool,
}

fn trusted(label: &str) -> Result<(), String> {
    if label == LABEL {
        Ok(())
    } else {
        Err("Only the meeting window can acknowledge recording.".into())
    }
}

impl Panel {
    /// Invalidate every outstanding witness. The old document may also
    /// have left a native taskbar entry that its replacement cannot own.
    pub fn replace(&self) -> bool {
        let mut doc = self.current.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *doc).taskbar_session.is_some()
    }

    // A stalled or finishing meeting still needs its Stop/save protection.
    // Only active capture may claim a recording indicator on the taskbar.
    fn transition(&self, state: MeetingState) -> bool {
        let recording = matches!(
            state,
            MeetingState::Recording | MeetingState::RecordingWithoutTranscript
        );
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        self.protected.store(state.is_running(), Ordering::Release);
        self.recording.store(recording, Ordering::Release);
        if !state.is_running() {
            current.painted = None;
            current.pending.take();
            current.handoff.take();
        }
        !recording && current.taskbar_session.take().is_some()
    }

    pub fn protected(&self) -> bool {
        self.protected.load(Ordering::Acquire)
    }

    fn taskbar_authorized(&self, session: &str) -> bool {
        let doc = self.current.lock().unwrap_or_else(|e| e.into_inner());
        self.recording.load(Ordering::Acquire)
            && doc.taskbar_session.as_deref() == Some(session)
            && doc.painted.as_deref() == Some(session)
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

/// The meeting window can't be closed while a meeting runs, by Alt+F4 or any
/// other way the system asks: its page holds edits that may not have reached
/// Rust yet, and it is what shows that something is being recorded.
pub(crate) fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() != LABEL {
        return;
    }
    let Some(panel) = window.try_state::<Panel>() else {
        return;
    };
    match event {
        tauri::WindowEvent::CloseRequested { api, .. } if panel.protected() => api.prevent_close(),
        tauri::WindowEvent::Destroyed => {
            panel.replace();
        }
        _ => {}
    }
}

// Windows often shows icons without text. Draw a 10px dot in the 16px
// taskbar overlay at display scale so the shell needn't enlarge a bitmap.
#[cfg(any(windows, test))]
fn recording_badge(scale: f64) -> tauri::image::Image<'static> {
    let size = ((16.0 * scale).round() as u32).clamp(16, 80);
    let center = f64::from(size) / 2.0;
    let radius = f64::from(size) * (5.0 / 16.0);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        let dy = f64::from(y) + 0.5 - center;
        for x in 0..size {
            let dx = f64::from(x) + 0.5 - center;
            // Fade only alpha across one physical pixel. Keep the button's
            // --signal red even under transparency to avoid a resampling halo.
            let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
            let alpha = (255.0 * coverage).round() as u8;
            rgba.extend_from_slice(&[0xff, 0x3f, 0x61, alpha]);
        }
    }
    tauri::image::Image::new_owned(rgba, size, size)
}

const RECORDING_TITLE: &str = "Recording • KnegisWhisper meeting";

pub(super) fn set_state(app: &AppHandle, state: MeetingState) {
    let Some(panel) = app.try_state::<Panel>() else {
        return;
    };
    if !panel.transition(state) {
        return;
    }
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    if state == MeetingState::Finishing {
        // Keep the restore target until the window closes, even during a
        // long whole-file pass initiated from another window.
        #[cfg(windows)]
        let _ = window.set_overlay_icon(None);
        let _ = window.set_title("Finishing • KnegisWhisper meeting");
    } else {
        if state == MeetingState::Stalled {
            // Let the user see why capture stopped and save what survived.
            let _ = window.unminimize();
        }
        meeting_window::reset_taskbar(&window);
    }
}

#[tauri::command]
pub fn meeting_panel_minimize<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, Panel>,
    document_id: String,
    session_id: String,
) -> Result<(), String> {
    panel.check(window.label(), &document_id)?;
    {
        let doc = panel.current.lock().unwrap_or_else(|e| e.into_inner());
        if !panel.recording.load(Ordering::Acquire) || doc.painted.as_ref() != Some(&session_id) {
            return Err("Wait for the recording indicator before minimizing.".into());
        }
    }
    // Establish a native recording indicator and restore surface before
    // WebView2 suspends animation frames. Never accept a generic hidden window.
    let minimize = || -> Result<(), String> {
        window
            .set_title(RECORDING_TITLE)
            .and_then(|()| window.set_skip_taskbar(false))
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            let scale = window.scale_factor().unwrap_or(1.0);
            window
                .set_overlay_icon(Some(recording_badge(scale)))
                .map_err(|e| e.to_string())?;
        }
        {
            let mut doc = panel.current.lock().unwrap_or_else(|e| e.into_inner());
            if doc.id != document_id
                || doc.painted.as_ref() != Some(&session_id)
                || !panel.recording.load(Ordering::Acquire)
            {
                return Err("The meeting changed.".into());
            }
            doc.taskbar_session = Some(session_id.clone());
        }
        window.minimize().map_err(|error| error.to_string())
    };
    if let Err(error) = minimize() {
        let reset = {
            let mut doc = panel.current.lock().unwrap_or_else(|e| e.into_inner());
            if doc.id == document_id && doc.taskbar_session.as_ref() == Some(&session_id) {
                doc.taskbar_session = None;
            }
            doc.taskbar_session.is_none()
        };
        if reset {
            meeting_window::reset_taskbar(&window);
        }
        return Err(error);
    }
    Ok(())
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

/// During a drag, another position can arrive between requesting a paint
/// and receiving its acknowledgement. Check and repair at both ends of
/// that interval. A hidden or minimized window never passes this check.
fn ensure_header(window: &WebviewWindow) -> bool {
    if visible(window) {
        return true;
    }
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return false;
    }
    crate::window_placement::clamp_into_work_area(window, "recording indicator");
    visible(window)
}

fn native_indicator(window: &WebviewWindow, panel: &Panel, session: &str) -> bool {
    panel.protected()
        && window.is_minimized().unwrap_or(false)
        && window.is_visible().unwrap_or(false)
        && window.title().is_ok_and(|title| title == RECORDING_TITLE)
        && panel.taskbar_authorized(session)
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
    if native_indicator(&window, &panel, session) {
        return Ok(());
    }
    let mut ready = ensure_header(&window);
    if restore && !ready {
        let _ = window.unminimize();
        let _ = meeting_window::apply_treatments(&window);
        meeting_window::show(app, meeting_window::Mode::Panel);
        meeting_window::set_activatable(app, true);
        if !visible(&window) {
            meeting_window::position(&window);
        }
        ready = ensure_header(&window);
    }
    if !ready {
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
                _ if native_indicator(&window, &panel, session) => return Ok(()),
                Err(_) if ensure_header(&window) => continue,
                Ok(Ok(())) if ensure_header(&window) && panel.protected() => {
                    panel.check(window.label(), &challenge.document_id)?;
                    let mut doc = panel.current.lock().unwrap_or_else(|e| e.into_inner());
                    if doc.id != challenge.document_id || !panel.protected() {
                        return Err("Meeting changed.".into());
                    }
                    doc.painted = Some(session.to_owned());
                    return Ok(());
                }
                Ok(Err(_)) if restore && panel.id() != challenge.document_id => break,
                _ => return Err("The meeting indicator is no longer visible.".into()),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn recording_badge_is_a_smooth_borderless_dot_at_native_scale() {
        for (scale, size) in [(1.0, 16), (1.25, 20), (1.5, 24), (2.0, 32)] {
            let badge = recording_badge(scale);
            assert_eq!((badge.width(), badge.height()), (size, size));
            let pixels = badge.rgba();
            let stride = size as usize * 4;
            let middle = pixels.chunks_exact(stride).nth(size as usize / 2).unwrap();
            assert_eq!(middle[3], 0);
            assert_eq!(middle[stride / 2 + 3], 255);
            let (across, _) = middle.as_chunks::<4>();
            let diameter: f64 = across.iter().map(|p| f64::from(p[3]) / 255.0).sum();
            assert!((diameter - 10.0 * scale).abs() < 0.1);
            let (all, _) = pixels.as_chunks::<4>();
            assert!(all.iter().any(|p| (1..255).contains(&p[3])));
            for pixel in all {
                assert_eq!(pixel[..3], [0xff, 0x3f, 0x61]);
            }
        }
    }

    #[test]
    fn minimization_requires_a_painted_session_and_expires_on_stop_or_document_change() {
        let panel = Panel::default();
        for stop in [true, false] {
            panel.transition(MeetingState::Recording);
            panel.current.lock().unwrap().taskbar_session = Some("one".into());
            assert!(!panel.taskbar_authorized("one"));
            panel.current.lock().unwrap().painted = Some("one".into());
            assert!(panel.taskbar_authorized("one"));
            assert!(!panel.taskbar_authorized("two"));
            if stop {
                panel.transition(MeetingState::Idle);
            } else {
                assert!(panel.replace());
                assert!(!panel.replace());
            }
            assert!(!panel.taskbar_authorized("one"));
        }
    }

    #[test]
    fn losing_captions_keeps_the_badge_but_stalled_or_finishing_audio_revokes_it() {
        for terminal in [MeetingState::Stalled, MeetingState::Finishing] {
            let panel = Panel::default();
            panel.transition(MeetingState::Recording);
            panel.current.lock().unwrap().painted = Some("one".into());
            panel.current.lock().unwrap().taskbar_session = Some("one".into());
            assert!(!panel.transition(MeetingState::RecordingWithoutTranscript));
            assert!(panel.taskbar_authorized("one"));
            assert!(panel.transition(terminal));
            assert!(panel.protected());
            assert!(!panel.taskbar_authorized("one"));
            assert!(!panel.recording.load(Ordering::Acquire));
        }
    }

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
        panel.transition(MeetingState::Recording);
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
        panel.transition(MeetingState::Idle);
        assert!(!panel.protected());
    }
}
