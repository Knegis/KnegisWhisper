/**
 * How the summary pane saves an edited summary so that the latest value the
 * editor shows is what ends up stored (plan 1 T2, KNEG review finding X-5).
 *
 * The pane keeps one serial save lane (`useAutosave`); this is what each save
 * in it does. It writes the editor's *latest* value, never an obsolete patch,
 * against the revision it last saw stored, and it judges every reply:
 *
 * - **A reply** is the text and revision the backend committed, read inside
 *   the edit's own transaction (`summary::edit_and_state`). It is ours when it
 *   is the attempted text at the pre-write revision + 1.
 * - **A delivered revision conflict** is a known outcome: nothing was written.
 *   The draft stays, with the conflict shown, until Retry or Discard. It never
 *   goes through the read-back below (review finding X-R18).
 * - **Any other failure** leaves the outcome unknown: the reply may have been
 *   lost after the write committed. The next save first reads storage back
 *   and settles, writes, or reports a conflict (`reconcile`). Owner decision
 *   D4 (2026-12-13): the attempted text at the pre-write revision + 1 counts
 *   as this pane's own write, even if another editor saved identical text at
 *   that moment.
 *
 * The editor normalises Markdown when it opens, so its first serialised text
 * can differ from the stored text. That first text stands for the stored text
 * it came from: a value equal to it is written back as the exact stored text,
 * and counts as unchanged only while storage still holds that text (X-R21).
 *
 * Whitespace at the very end of the document is no change. Markdown renders
 * nothing for it, and the editor adds a trailing empty paragraph after the
 * first edit, outside its undo history, so undoing an edit to a summary that
 * ends in a list serialises with an extra newline (measured in
 * `tools/visual-check/summary-undo.mjs`).
 */

/** What storage holds, or held when last seen. */
export type Stored = { revision: number; content: string | null };

/** The stored text an editor was created from, and the editor's first serialised form of it. */
export type Base = { raw: string | null; ready: string | null };

/** A write: what storage held when it was sent, and the exact text sent. */
export type Attempt = { before: Stored; value: string };

export type Failure = "conflict" | "refused" | "unknown";

/** Whether the last write's outcome is known, unknown (a lost reply), or a conflict. */
export type Outcome = "known" | "unknown" | "conflict";

export type Decision = { kind: "settle" } | { kind: "write"; against: Stored } | { kind: "conflict" };

/** The backend's words for a refused revision (`summary::edit`). Until typed errors land (plan 1 T11), recognised by text. */
export const SUMMARY_CHANGED = "Summary changed. Reload before saving.";

/** What the pane says about a conflict, next to its Retry save button. */
export const SUMMARY_CONFLICT_NOTICE = "The summary changed elsewhere since your last save. Retry save to replace it with your draft.";

/** Refusals that are known not to have written anything. */
const REFUSALS = ["This note is in Trash. Restore it to edit it.", "This note no longer exists."];

const text = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Equal, or different only in whitespace at the end of the document. */
const same = (a: string, b: string) => a === b || a.trimEnd() === b.trimEnd();

/** The exact text to store for an editor value. */
export function toStored(value: string, base: Base): string {
  return base.raw !== null && base.ready !== null && (same(value, base.ready) || same(value, base.raw)) ? base.raw : value;
}

/** Whether storage already holds what the editor shows. */
export function holds(stored: Stored, value: string, base: Base): boolean {
  const content = stored.content ?? "";
  return same(value, content) || same(toStored(value, base), content);
}

export function classify(error: unknown): Failure {
  const message = text(error);
  if (message.includes(SUMMARY_CHANGED)) return "conflict";
  if (REFUSALS.some(refusal => message.includes(refusal))) return "refused";
  return "unknown";
}

/** What storage, read back after a write whose outcome is unknown, says to do with the latest value. */
export function reconcile(attempt: Attempt, storage: Stored, latest: string, base: Base): Decision {
  if (holds(storage, latest, base)) return { kind: "settle" };
  const ours = isOwnReply(attempt, storage);
  const untouched = storage.revision === attempt.before.revision && storage.content === attempt.before.content;
  return ours || untouched ? { kind: "write", against: storage } : { kind: "conflict" };
}

export function isOwnReply(attempt: Attempt, reply: Stored): boolean {
  return reply.revision === attempt.before.revision + 1 && reply.content === attempt.value;
}

export type SummaryIo<S extends Stored> = {
  update: (revision: number, content: string) => Promise<S>;
  read: () => Promise<S>;
};

export class SummarySaver<S extends Stored> {
  /** What storage holds as this pane last confirmed it. */
  confirmed: S | null = null;
  outcome: Outcome = "known";
  private base: Base = { raw: null, ready: null };
  private attempt: Attempt | null = null;
  private rebaseline = false;
  /** Counts changes to `confirmed` made by saves, so a refresh begun before one is dropped. */
  private writes = 0;

  constructor(
    private readonly io: SummaryIo<S>,
    private readonly latest: () => string,
  ) {}

  /** The editor was (re)created from this stored state. */
  rebase(state: S): void {
    this.confirmed = state;
    this.base = { raw: state.content, ready: null };
    this.attempt = null;
    this.outcome = "known";
    this.rebaseline = false;
  }

  /** A newer stored state, shown in the same editor. */
  confirm(state: S): void {
    this.confirmed = state;
  }

  /** The editor's first serialised text of its stored text. */
  ready(value: string): void {
    if (this.base.ready === null) this.base = { ...this.base, ready: value };
  }

  /** True when an edit needs no write: storage holds it, and the last write's outcome is known. */
  settles(value: string): boolean {
    return this.outcome === "known" && this.confirmed !== null && holds(this.confirmed, value, this.base);
  }

  /** After a failure with a newer edit queued: only a lost reply is worth carrying on through a read-back. */
  continuesAfterFailure(): boolean {
    return this.outcome === "unknown";
  }

  /** Retry after a conflict reads storage as the new baseline first, then writes the draft over it. */
  requestRetry(): void {
    if (this.outcome === "conflict") this.rebaseline = true;
  }

  /** The draft was discarded: its failure goes with it. */
  discard(): void {
    this.attempt = null;
    this.outcome = "known";
    this.rebaseline = false;
  }

  refreshToken(): number {
    return this.writes;
  }

  /** Whether a refresh begun at `token` may replace what the pane shows. */
  accepts(token: number, reply: S): boolean {
    return token === this.writes && (this.confirmed === null || reply.revision >= this.confirmed.revision);
  }

  /** One save in the pane's lane: at most one read-back and one write, of the latest value. */
  async save(): Promise<void> {
    if (this.confirmed === null) return;
    if (this.rebaseline) {
      this.rebaseline = false;
      const storage = await this.io.read();
      this.adopt(storage);
    } else if (this.outcome === "conflict") {
      throw new Error(SUMMARY_CONFLICT_NOTICE);
    } else if (this.outcome === "unknown" && this.attempt !== null) {
      const attempt = this.attempt;
      const storage = await this.io.read();
      const decision = reconcile(attempt, storage, this.latest(), this.base);
      if (decision.kind === "conflict") {
        this.outcome = "conflict";
        throw new Error(SUMMARY_CONFLICT_NOTICE);
      }
      this.adopt(storage);
    }
    await this.write();
  }

  private adopt(storage: S): void {
    this.confirmed = storage;
    this.attempt = null;
    this.outcome = "known";
    this.writes += 1;
  }

  private async write(): Promise<void> {
    const confirmed = this.confirmed;
    if (confirmed === null) return;
    const value = this.latest();
    if (holds(confirmed, value, this.base)) return;
    const attempt: Attempt = { before: { revision: confirmed.revision, content: confirmed.content }, value: toStored(value, this.base) };
    this.attempt = attempt;
    let reply: S;
    try {
      reply = await this.io.update(attempt.before.revision, attempt.value);
    } catch (error) {
      const failure = classify(error);
      if (failure === "conflict") {
        this.outcome = "conflict";
        throw new Error(SUMMARY_CONFLICT_NOTICE);
      }
      if (failure === "refused") this.attempt = null;
      else this.outcome = "unknown";
      throw error;
    }
    if (!isOwnReply(attempt, reply)) {
      // `edit_and_state` replies with its own commit, so this is defensive.
      this.outcome = "conflict";
      throw new Error(SUMMARY_CONFLICT_NOTICE);
    }
    this.adopt(reply);
  }
}
