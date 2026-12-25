import { listen, type Event } from "@tauri-apps/api/event";
/** Renders authoritative dictation state; the floating control shares the same pipeline. */
import { useEffect, useRef, useState } from "react";
import { getDictationState, onDictationState, onOverlayDictationError, onOverlayDictationNotice, toggleOverlayDictation, getOverlayPreferences, onOverlayPreferences, dragOverlay, setOverlayMessage, setOverlayLanguageMenu, type SessionState, type OverlayPreferences } from "./lib/ipc";
import { microphoneState, isMicrophoneDrag } from "./lib/microphone";
import { Icon } from "./components/Icon";
import { LevelMeter } from "./components/LevelMeter";
import { StatusDot } from "./components/Row";
import { cutShortNote } from "./lib/cutShort";
import { listenAllUntilDisposed, listener } from "./lib/tauriEvents";
import "./styles.css";
export function Overlay() {
  const [state, setState] = useState<SessionState | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [prefs, setPrefs] = useState<OverlayPreferences | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** A dictation was typed but cut short (KNEG-602): said here, where the dictating person is looking. */
  const [notice, setNotice] = useState<string | null>(null);
  const [holdHover, setHoldHover] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [anchorOffset, setAnchorOffset] = useState({ x: 0, y: 0 });
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const pointerClick = useRef(false);
  const gesture = useRef<{
    x: number;
    y: number;
    dragged: boolean;
  } | null>(null);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const moveQueued = useRef(false);
  const enqueue = (phase: "start" | "move" | "end" | "cancel") => {
    if (phase === "move" && moveQueued.current)
      return queue.current;
    if (phase === "move")
      moveQueued.current = true;
    queue.current = queue.current.then(() => dragOverlay(phase)).catch(e => { setError(String(e)); }).finally(() => { if (phase === "move")
      moveQueued.current = false; });
    return queue.current;
  };
  useEffect(() => {
    let revision = 0;
    let prefRevision = 0;
    const failed = (e: unknown) => { setUnavailable(true); setError(String(e)); };
    return listenAllUntilDisposed([
      listener<Event<{ x: number; y: number }>>(handler => listen("overlay-anchor-offset", handler), event => setAnchorOffset(event.payload)),
      listener<Event<boolean>>(handler => listen("overlay-language-menu", handler), event => setMenuOpen(event.payload)),
      listener<unknown>(handler => listen("overlay-outside-click", handler), () => setMenuOpen(false)),
      listener(onDictationState, value => {
        revision++;
        setState(value);
        setUnavailable(false);
        // A new dictation, however it was started, clears what the last one said
        // (the review of 8208148): a hotkey start never passes through act().
        if (value === "recording") { setError(null); setNotice(null); }
      }),
      listener(onOverlayPreferences, value => { prefRevision++; setPrefs(value); }),
      listener(onOverlayDictationError, message => { setNotice(null); setError(message); }),
      listener(onOverlayDictationNotice, why => { setError(null); setNotice(cutShortNote(why)); }),
    ], failed, live => {
      const before = revision;
      const beforePrefs = prefRevision;
      void Promise.all([
        getDictationState().then(value => { if (live() && before === revision) setState(value); }),
        getOverlayPreferences().then(value => { if (live() && beforePrefs === prefRevision) setPrefs(value); }),
      ]).catch(e => { if (live()) failed(e); });
    });
  }, []);
  useEffect(() => { setError(null); setNotice(null); setMenuOpen(false); }, [prefs?.enabled]);
  useEffect(() => {
    if (prefs?.enabled) void setOverlayMessage(error !== null || notice !== null).catch(() => { });
  }, [error, notice, prefs?.enabled]);
  useEffect(() => {
    if (prefs?.enabled) void setOverlayLanguageMenu(menuOpen).catch(e => setError(String(e))).finally(() => setHoldHover(false));
  }, [menuOpen, prefs?.enabled]);
  useEffect(() => {
    if (!menuOpen) return;
    const closeOutside = (event: PointerEvent) => {
      if (event.target instanceof Element && !event.target.closest(".microphone-language-menu, .microphone-language-toggle")) setMenuOpen(false);
    };
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape") setMenuOpen(false); };
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("keydown", escape);
    return () => { document.removeEventListener("pointerdown", closeOutside); document.removeEventListener("keydown", escape); };
  }, [menuOpen]);
  const act = async () => {
    if (inFlight.current || state === null || (state !== "idle" && state !== "recording"))
      return;
    setMenuOpen(false);
    inFlight.current = true;
    setPending(true);
    setError(null);
    setNotice(null);
    try {
      await toggleOverlayDictation();
    }
    catch (e) {
      setError(String(e));
    }
    finally {
      // A failed start/finish must never leave a guessed recording state.
      try {
        setState(await getDictationState());
      }
      catch {
        setState(null);
        setUnavailable(true);
      }
      inFlight.current = false;
      setPending(false);
    }
  };
  if (!prefs?.enabled) {
    // Rust shows the box for a few seconds with why the last dictation failed or was cut
    // short: with the floating microphone off nothing else on screen says so (KNEG-721).
    const said = state === "idle" ? error ?? notice : null;
    if (said !== null) return <div className="overlay overlay-said" role={error ? "alert" : "status"}><StatusDot tone={error ? "bad" : "off"} /><span className="overlay-message">{said}</span></div>;
    const label = state === null ? unavailable ? "State unknown" : "..." : state === "recording" ? "Recording" : state === "transcribing" ? "Transcribing" : state === "inserting" ? "Inserting" : "Ready";
    // The microphone's live level beside "Recording" (KNEG-371), mounted only while recording.
    return <div className={`overlay overlay-${state ?? "idle"}`}><span className={`indicator indicator-${state === "recording" ? "recording" : "idle"}`} aria-hidden="true"/><span className="overlay-text">{label}</span>{state === "recording" ? <LevelMeter session="dictation" source="microphone" segments={8} className="overlay-level"/> : null}{state === "transcribing" ? <span className="overlay-dots" aria-hidden="true"><span /><span /><span /></span> : null}</div>;
  }
  const view = microphoneState(state, unavailable);
  return <div className={`microphone-overlay ${prefs.vertical ? "is-vertical" : ""}`}>
  {!menuOpen && !error && notice && <div className="microphone-error microphone-notice" role="status"><div className="microphone-error-head"><span className="microphone-error-text"><StatusDot tone="off" /><span>{notice}</span></span><button className="microphone-error-close" aria-label="Dismiss message" onClick={() => setNotice(null)}><Icon name="close" size={14} /></button></div></div>}
  {!menuOpen && error && <div className="microphone-error" role="alert"><div className="microphone-error-head"><span className="microphone-error-text"><StatusDot tone="bad" /><span>{error}</span></span><button className="microphone-error-close" aria-label="Dismiss message" onClick={() => setError(null)}><Icon name="close" size={14} /></button></div>{state === null && <button className="microphone-error-retry" onClick={() => { void getDictationState().then(value => { setState(value); setUnavailable(false); setError(null); }).catch(e => setError(String(e))); }}>Retry status</button>}</div>}
  <div key="microphone-controls" role="group" aria-label="Dictation controls" className={`microphone-controls ${holdHover ? "hold-hover" : ""}`} style={{ transform: `translate(${anchorOffset.x}px, ${anchorOffset.y}px)` }}>
  <button className={`floating-microphone ${view.recording ? "is-recording" : ""} ${view.busy ? "is-busy" : ""}`} data-expanded={state !== "idle" || pending || error !== null} aria-label={view.label} title={`${view.label}. Drag to move.`} aria-disabled={view.disabled || pending} aria-busy={view.busy || pending} onPointerDown={e => {
      if (menuOpen || e.button !== 0)
        return;
      e.preventDefault();
      pointerClick.current = true;
      e.currentTarget.setPointerCapture(e.pointerId);
      gesture.current = { x: e.screenX, y: e.screenY, dragged: false };
      void enqueue("start");
    }} onPointerMove={e => {
      const g = gesture.current;
      if (!g)
        return;
      g.dragged ||= isMicrophoneDrag(e.screenX, e.screenY, g.x, g.y);
      if (g.dragged)
        void enqueue("move");
    }} onPointerUp={e => {
      const g = gesture.current;
      gesture.current = null;
      if (!g)
        return;
      e.currentTarget.releasePointerCapture(e.pointerId);
      void enqueue(g.dragged ? "end" : "cancel").then(() => { if (!g.dragged && !view.disabled && !pending)
        void act(); });
    }} onPointerCancel={() => { gesture.current = null; void enqueue("cancel"); }} onLostPointerCapture={() => { if (gesture.current) {
    gesture.current = null;
    void enqueue("cancel");
  } }} onClick={e => { if (menuOpen) { void act(); return; } if (pointerClick.current) {
    pointerClick.current = false;
    return;
  } if (e.detail === 0 && !view.disabled && !pending)
    void act(); }}>
   {view.busy ? <span className="microphone-dots" aria-hidden="true"><span /><span /><span /></span> : view.recording ? <span className="microphone-rec-dot" aria-hidden="true"/> : <span className="microphone-glyph" aria-hidden="true"/>}
   {/* The live level beside the dot while recording (KNEG-371). The dot stays the recording flag: it is the privacy indicator, and a level-driven one would look idle through a pause. */}
   {view.recording ? <LevelMeter session="dictation" source="microphone" segments={6} className="microphone-level"/> : null}
  </button>
  <button type="button" className="microphone-language-toggle" aria-label="Choose dictation languages" aria-expanded={menuOpen} title="Dictation languages" onClick={() => { setHoldHover(true); setMenuOpen(value => !value); }}><Icon name={menuOpen ? "close" : "chevronRight"} size={16} /></button>
  </div>
  <span className="microphone-status" aria-live="polite">{view.label}</span>
 </div>;
}
