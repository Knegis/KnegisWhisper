import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";

import { scrollBehavior } from "../lib/followScroll";
import type { MoveTarget, TranscriptRow } from "../lib/ipc";
import { lineCount, movesAny, moveTarget, newNameSuggestions, noteSpeakers, wholeSpeaker } from "../lib/speakerMoves";
import { message } from "../lib/useRefresh";

/** The lines being given to another speaker, and the note's rows, which say who there is to give them to. */
export type ChangeTarget = { turnKey: string; lines: readonly TranscriptRow[]; rows: readonly TranscriptRow[] };

/**
 * Gives lines of the transcript to another speaker (KNEG-578): the analysis heard two people as
 * one, or one as two, and a rename names a label, not a line. Opened under a turn and drawn as the
 * rename form is. The note's speakers and names for someone new fill one field, and nothing is
 * moved until Move is pressed.
 */
export function ChangeSpeakerForm({ target, suggestions, onMove, onClose }: {
  target: ChangeTarget;
  suggestions: readonly string[];
  /** Moves the lines and closes the form. The turn it is under may be gone by then: its lines are somebody else's. */
  onMove: (lines: readonly TranscriptRow[], to: MoveTarget) => Promise<void>;
  onClose: () => void;
}) {
  const { lines, rows } = target;
  const speakers = useMemo(() => noteSpeakers(rows), [rows]);
  const whole = useMemo(() => wholeSpeaker(rows, lines), [rows, lines]);
  // The form stays open while a selection changes. Only the exact selection the
  // reader expanded can authorize moving every line by that speaker.
  const [expandedSelection, setExpandedSelection] = useState<readonly TranscriptRow[] | null>(null);
  const everyLine = expandedSelection === lines;
  const [value, setValue] = useState("");
  // The speaker whose pill was pressed, until something is typed: two can share a name.
  const [picked, setPicked] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const fieldId = useId();
  const formRef = useRef<HTMLFormElement>(null);
  const fieldRef = useRef<HTMLInputElement>(null);

  const reach = whole !== null && everyLine ? rows.filter(row => row.speakerId === whole.id) : lines;
  const to = moveTarget(value, picked, speakers);
  // Someone who has every line already is nobody to give them to.
  const others = speakers.filter(speaker => reach.some(row => row.speakerId !== speaker.id));
  const names = newNameSuggestions(value, suggestions, speakers);
  const heading = `Change speaker for ${lineCount(reach.length)}`;

  // As the rename form does: near the foot of the column it would open behind the player card.
  useEffect(() => {
    formRef.current?.scrollIntoView({ block: "nearest", behavior: scrollBehavior() });
  }, []);

  const move = async (next: MoveTarget) => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await onMove(reach, next);
    } catch (cause) {
      setError(message(cause));
    } finally {
      setSaving(false);
    }
  };
  const onSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (to !== null && movesAny(reach, to)) void move(to);
  };
  const fill = (name: string, id: string | null) => { setValue(name); setPicked(id); fieldRef.current?.focus(); };

  return <form ref={formRef} className="transcript-rename transcript-change" aria-label={heading} onSubmit={onSubmit} onKeyDown={event => {
    if (event.key === "Escape") { event.preventDefault(); onClose(); }
  }}>
    <label className="section-label" htmlFor={fieldId}>who said this</label>
    {others.length > 0 ? <div className="transcript-rename-suggestions" role="group" aria-label="Speakers in this note">
      {others.map(speaker => <button key={speaker.id} type="button" className="language-pill" title={speaker.name} disabled={saving}
        aria-pressed={to?.kind === "speaker" && to.id === speaker.id} onClick={() => fill(speaker.name, speaker.id)}>{speaker.name}</button>)}
    </div> : null}
    <input id={fieldId} ref={fieldRef} type="text" autoFocus autoComplete="off" maxLength={100} placeholder="Someone new"
      value={value} onChange={event => { setValue(event.target.value); setPicked(null); }} />
    {names.length > 0 ? <div className="transcript-rename-suggestions" role="group" aria-label="Names for someone new">
      {names.map(name => <button key={name} type="button" className="language-pill" title={name} disabled={saving}
        aria-pressed={to?.kind === "new" && to.name.toLocaleLowerCase() === name.toLocaleLowerCase()} onClick={() => fill(name, null)}>{name}</button>)}
    </div> : null}
    {whole !== null ? <div className="transcript-rename-suggestions" role="group" aria-label="Lines to move">
      <button type="button" className="language-pill" disabled={saving} aria-pressed={!everyLine} onClick={() => setExpandedSelection(null)}>
        {lines.length === 1 ? "This line" : `These ${lines.length} lines`}
      </button>
      <button type="button" className="language-pill" title={`Every line by ${whole.name}`} disabled={saving} aria-pressed={everyLine} onClick={() => setExpandedSelection(lines)}>
        Every line by {whole.name}
      </button>
    </div> : null}
    <div className="transcript-rename-actions">
      {movesAny(reach, { kind: "detected" }) ? <button type="button" disabled={saving} onClick={() => { void move({ kind: "detected" }); }}>Use the detected speaker</button> : null}
      <button type="button" disabled={saving} onClick={onClose}>Cancel</button>
      <button type="submit" className="primary" disabled={saving || !movesAny(reach, to)}>Move {lineCount(reach.length)}</button>
    </div>
    {error && <p className="error" role="alert">{error}</p>}
  </form>;
}
