import { useEffect, useRef, useState } from "react";
import { Icon } from "../../components/Icon";
import { LearnMore } from "../../components/LearnMore";
import {
  getNoteSummaries,
  deleteMeetingRecordings,
  recoverMeetingRecording,
  type MeetingOutcome,
  type MeetingState,
  type RecoverableRecording,
} from "../../lib/ipc";
import { meetingOutcomeLabel } from "../../lib/labels";
import { interruptedTitle, recentMeta, recentPicture } from "../../lib/meetingView";
import { interruptedMeta, unfinishedSummary, UNFINISHED_PILLS } from "../../lib/interruptedNotice";
import type { ViewId } from "../../lib/navigation";
import { message } from "../../lib/useRefresh";
import type { Refreshed } from "../../lib/useRefresh";
import { ReadScope } from "../../lib/readScope";

type HistoryProps = {
  compact: boolean;
  current: MeetingState;
  recentRead: Refreshed<Awaited<ReturnType<typeof getNoteSummaries>>>;
  reloadRecent: () => Promise<void>;
  reload: () => Promise<void>;
  recoverable: RecoverableRecording[];
  recovery: ReturnType<typeof useRecordingRecovery>;
  deleteAfterSaving: boolean;
  warning: string | null;
  onGoTo: (id: ViewId) => void;
  onOpenNote: (id: number) => void;
};

/** "Recording from 1 Sep" as it reads inside a sentence. */
function lowerFirst(text: string): string {
  return text.charAt(0).toLowerCase() + text.slice(1);
}

export function MeetingHistory({ compact, current, recentRead, reloadRecent, reload,
  recoverable, recovery, deleteAfterSaving, warning, onGoTo, onOpenNote }: HistoryProps) {
  const { recoveringKey, deletingKey, recover, deleteRecordings, reviewing, setReviewing } = recovery;
  const recent = recentRead.data;
  const now = new Date();
  const pictureIndex = (position: number) => String(position + 1).padStart(2, "0");
  const recoverButton = (candidate: RecoverableRecording, title: string) => {
    const busy = recoveringKey === candidate.storageKey;
    return (
      <button
        type="button"
        className="pill"
        aria-label={`${busy ? "Recovering" : "Recover"} ${candidate.title ?? lowerFirst(title)}`}
        disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
        onClick={() => recover(candidate)}
      >
        {busy ? "Recovering…" : "Recover"}
      </button>
    );
  };

  return (
    <section className="recent" aria-labelledby="recent-title">
      {compact ? (
        <h2 id="recent-title" className="section-label">recent</h2>
      ) : (
        <div className="history-head">
          <div className="history-title">
            <h2 id="recent-title" className="section-label">recent</h2>
            <span className="history-privacy">
              <Icon name="lock" size={16} />
              {deleteAfterSaving ? "Recordings are deleted after transcribing." : "Recordings are saved on this computer."}
            </span>
          </div>
          <div className="history-actions">
            <button type="button" className="pill" onClick={() => onGoTo("calendar")}>
              <Icon name="calendar" size={16} />
              Calendar
            </button>
          </div>
        </div>
      )}
      {/* Recent's own states, since it is read on its own: a failure to
          list notes says so here and offers to read again, and leaves the
          recording controls beside it alone. */}
      {recentRead.error !== null ? (
        <div className="recent-error" role="alert">
          <p className="error">{`Couldn't load recent meetings: ${recentRead.error}`}</p>
          <button type="button" className="pill" onClick={() => { void reloadRecent(); }}>
            Try again
          </button>
        </div>
      ) : null}
      {recent === null && recentRead.error === null ? <p className="history-note">Loading recent meetings…</p> : null}
      {warning && <p className="caveat warn" role="alert">{warning} <button type="button" className="pill" onClick={() => { void reload(); }}>Retry recovery check</button></p>}
      {!warning && recent !== null && recent.length === 0 && recoverable.length === 0 ? <p className="history-note">No meetings saved yet.</p> : null}
      {/*
        Recordings with no note, first, as KNEG-562 ruled: one is the thing to
        act on, and after twenty saved meetings it was below everything else.
        One line for all of them, where each was a card ahead of every saved
        meeting (KNEG-575). The list waits behind Review, however few there
        are. Each can be recovered or deleted, and deleting asks first.
      */}
      {!compact && recoverable.length > 0 ? (
        <div className="unfinished">
          <div className="unfinished-head">
            <span className="unfinished-count">
              <span className="recent-interrupted-mark" aria-hidden="true" />
              {unfinishedSummary(recoverable.length)}
            </span>
            <span className="unfinished-note">Not notes yet. The recordings are kept on this computer.</span>
            <button type="button" className="pill" aria-expanded={reviewing} aria-controls="unfinished-list" onClick={() => setReviewing((open) => !open)}>
              {reviewing ? "Hide" : "Review"}
            </button>
          </div>
          {reviewing ? (
            <>
              <ul className="unfinished-list" id="unfinished-list">
                {recoverable.map((candidate) => {
                  // The name it was given before Start, from the plan Rust kept
                  // beside it (KNEG-365); otherwise when it started. The storage
                  // key is the title's tooltip.
                  const title = candidate.title ?? interruptedTitle(candidate.storageKey, now);
                  const deleting = deletingKey === candidate.storageKey || deletingKey === "*";
                  return (
                    <li className="unfinished-item" key={candidate.storageKey}>
                      <span className="unfinished-text">
                        <span className="recent-interrupted-title" title={candidate.storageKey}>{title}</span>
                        <span className="recent-interrupted-meta">{interruptedMeta(candidate)}</span>
                      </span>
                      <span className="unfinished-actions">
                        {recoverButton(candidate, title)}
                        <button
                          type="button"
                          className="pill"
                          aria-label={`${deleting ? "Deleting" : "Delete"} ${candidate.title ?? lowerFirst(title)}`}
                          disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
                          onClick={() => deleteRecordings([candidate])}
                        >
                          {deleting ? "Deleting…" : "Delete"}
                        </button>
                      </span>
                    </li>
                  );
                })}
              </ul>
              {recoverable.length > 1 ? (
                <button
                  type="button"
                  className="pill unfinished-all"
                  disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
                  onClick={() => deleteRecordings(recoverable)}
                >
                  {`Delete all ${recoverable.length}`}
                </button>
              ) : null}
            </>
          ) : null}
        </div>
      ) : null}
      {(recent !== null && recent.length > 0) || (compact && recoverable.length > 0) ? (
        <div className={compact ? "recent-pills" : "recent-grid"}>
          {/* While a meeting has the page, the same recordings as a line of
              pills, the first few of them: nothing can be recovered or deleted
              until the meeting ends, so the rest are a count. */}
          {compact ? recoverable.slice(0, UNFINISHED_PILLS).map((candidate) => {
            const title = candidate.title ?? interruptedTitle(candidate.storageKey, now);
            return (
              <div className="recent-pill recent-pill-interrupted" key={candidate.storageKey}>
                <span className="recent-interrupted-label">interrupted</span>
                <span className="recent-title" title={candidate.storageKey}>{title}</span>
                {recoverButton(candidate, title)}
              </div>
            );
          }) : null}
          {compact && recoverable.length > UNFINISHED_PILLS ? (
            <div className="recent-pill recent-pill-interrupted recent-pill-more">
              <span className="recent-interrupted-label">{`and ${recoverable.length - UNFINISHED_PILLS} more unfinished`}</span>
            </div>
          ) : null}
          {(recent ?? []).map((note, position) => {
            const meta = recentMeta(note.createdAt, note.audioDurationSeconds, now).toLowerCase();
            return compact ? (
              <button type="button" key={note.id} className="recent-pill" title={note.title} onClick={() => onOpenNote(note.id)}>
                <span className="recent-index">{pictureIndex(position)}</span>
                <span className="recent-title">{note.title}</span>
                {meta === "" ? null : <span className="recent-pill-meta">{meta}</span>}
              </button>
            ) : (
              <button type="button" key={note.id} className="recent-tile" title={note.title} onClick={() => onOpenNote(note.id)}>
                <span className="recent-picture" data-picture={recentPicture(note.id)}>
                  <span className="recent-art" aria-hidden="true" />
                  <span className="recent-name">
                    <span className="recent-index">{pictureIndex(position)}</span>
                    <span className="recent-title">{note.title}</span>
                  </span>
                </span>
                {meta === "" ? null : <span className="recent-meta">{meta}</span>}
              </button>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}

export function useRecordingRecovery(reload: () => Promise<void>) {
  const [recoveringKey, setRecoveringKey] = useState<string | null>(null);
  const [deletingKey, setDeletingKey] = useState<string | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const [recoveryOutcome, setRecoveryOutcome] = useState<MeetingOutcome | null>(null);
  const [recoveryError, setRecoveryError] = useState<string | null>(null);
  const [scope] = useState(() => new ReadScope());
  const pending = useRef(false);
  useEffect(() => () => scope.invalidate(), [scope]);

  const run = async (key: string, operation: () => Promise<MeetingOutcome | void>, deleting: boolean) => {
    if (pending.current) return;
    pending.current = true;
    const valid = scope.next();
    const busy = deleting ? setDeletingKey : setRecoveringKey;
    busy(key);
    setRecoveryError(null);
    setRecoveryOutcome(null);
    try {
      const result = await operation();
      if (valid() && result) setRecoveryOutcome(result);
    } catch (cause) {
      if (valid()) setRecoveryError(message(cause));
    } finally {
      if (valid()) await reload();
      pending.current = false;
      if (valid()) busy(null);
    }
  };

  const recover = (candidate: RecoverableRecording) =>
    void run(candidate.storageKey, () => recoverMeetingRecording(candidate.storageKey), false);
  const deleteRecordings = (candidates: readonly RecoverableRecording[]) => {
    const keys = candidates.map(candidate => candidate.storageKey);
    void run(keys.length === 1 ? keys[0]! : "*", () => deleteMeetingRecordings(keys), true);
  };
  return { recoveringKey, deletingKey, recoveryError, recoveryOutcome, reviewing, setReviewing, recover, deleteRecordings };
}

export function RecoveryStatus({ recovery, recoverable }: Pick<HistoryProps, "recovery" | "recoverable">) {
  const { recoveringKey, recoveryOutcome, recoveryError } = recovery;
  const now = new Date();
  return (
    <>
      {recoveringKey !== null ? (
        <p className="control-note" role="status">
          Recovering{" "}
          {recoverable.find((candidate) => candidate.storageKey === recoveringKey)?.title ??
            `the ${lowerFirst(interruptedTitle(recoveringKey, now))}`}
          …
        </p>
      ) : null}
      {recoveryOutcome && <OutcomeCaveat outcome={recoveryOutcome} />}
      {recoveryError && <p className="error" role="alert">{recoveryError}</p>}
    </>
  );
}

/**
 * How a meeting ended, with the note's id and the recording's path behind
 * Learn more (KNEG-354).
 */
export function OutcomeCaveat({ outcome }: { outcome: MeetingOutcome }) {
  const { text, more } = meetingOutcomeLabel(outcome);
  return (
    <>
      <p className="caveat">{text}</p>
      {more ? (
        <LearnMore>
          <p>{more}</p>
        </LearnMore>
      ) : null}
    </>
  );
}
