import { writeCode } from "./writeError.js";

export type NoteText = { title: string; content: string };
type Changes = Partial<NoteText>;
type GuardedChanges = Changes & { expectedTitle?: string; expectedContent?: string };
type Storage = {
  read: () => Promise<(NoteText & { trashedAt?: string | null }) | null>;
  write: (changes: GuardedChanges) => Promise<boolean>;
};
const keys = ["title", "content"] as const;

function conflict(): never {
  throw Object.assign(new Error("This note changed in another window. Choose which version to keep."), { code: "conflict" });
}

/** One instance per open note. A lost reply never permits a blind retry.
 * Guard only the fields this editor changed, including during explicit replacement. */
export class NoteSaver {
  private uncertain: Changes | null = null;
  private conflictFields: Changes | null = null;
  private confirmed: NoteText;
  private initial: string;
  private readyValue: string | null = null;
  private strippedTitle = false;

  constructor(initial: NoteText, private readonly io: Storage) {
    this.confirmed = { title: initial.title, content: initial.content };
    this.initial = initial.content;
  }

  ready(content: string, strippedTitle = false) {
    if (this.readyValue !== null) return;
    this.readyValue = content;
    this.strippedTitle = strippedTitle;
  }
  needsReadBack() { return this.uncertain !== null; }

  async save(patch: Changes, replace = false): Promise<Changes> {
    const latest = { ...patch };
    // Permission to replace applies only to the conflict being resolved. A
    // later uncertain write must still detect intervening edits on read-back.
    replace = replace && this.conflictFields !== null;
    if (this.conflictFields && !replace) conflict();

    const applied: Changes = {};
    const previous = this.uncertain ?? this.conflictFields;
    if (previous) {
      const row = await this.io.read();
      if (!row) throw Object.assign(new Error("This note no longer exists."), { code: "missing" });
      if (row.trashedAt) throw Object.assign(new Error("Restore the note from Trash to save your edit."), { code: "trashed" });
      for (const key of keys) {
        if (previous[key] === undefined) continue;
        if (!replace && row[key] !== previous[key] && row[key] !== this.confirmed[key] && row[key] !== latest[key]) {
          this.conflictFields = previous;
          this.uncertain = null;
          conflict();
        }
      }
      for (const key of keys) {
        if (previous[key] !== undefined) {
          this.confirmed[key] = row[key];
          if (row[key] === latest[key]) applied[key] = row[key];
        }
      }
      this.uncertain = null;
      this.conflictFields = null;
    }
    // An ordinary Markdown normalization is reversible. A heading removed
    // by the editor must never be written back after an actual body edit.
    if (latest.content === this.readyValue && (!this.strippedTitle || this.confirmed.content === this.initial)) {
      latest.content = this.initial;
    }
    const change: Changes = {};
    const request: GuardedChanges = {};
    if (latest.title !== undefined && latest.title !== this.confirmed.title) {
      change.title = request.title = latest.title;
      request.expectedTitle = this.confirmed.title;
    }
    if (latest.content !== undefined && latest.content !== this.confirmed.content) {
      change.content = request.content = latest.content;
      request.expectedContent = this.confirmed.content;
    }
    if (Object.keys(change).length === 0) return this.tidyAfterRename(patch, applied);
    try {
      if (!(await this.io.write(request))) {
        throw Object.assign(new Error("This note no longer exists."), { code: "missing" });
      }
    } catch (error) {
      const code = writeCode(error);
      if (code === "unknown-commit") this.uncertain = change;
      if (code === "conflict") this.conflictFields = change;
      throw error;
    }
    Object.assign(this.confirmed, change);
    return this.tidyAfterRename(patch, { ...applied, ...change });
  }

  /** Older notes start with a redundant copy of the title. Clean that up
   * separately so an external body edit cannot reject or undo the rename. */
  private async tidyAfterRename(patch: Changes, applied: Changes): Promise<Changes> {
    const ready = this.readyValue;
    if (!this.strippedTitle || applied.title === undefined || ready === null || patch.content !== ready ||
        this.initial === ready || this.confirmed.content !== this.initial) return applied;
    let updated = false;
    try {
      updated = await this.io.write({ content: ready, expectedContent: this.initial });
    } catch (error) {
      if (writeCode(error) === "unknown-commit") {
        try { updated = (await this.io.read())?.content === ready; }
        catch { this.uncertain = { content: ready }; }
      }
    }
    if (updated) this.initial = this.confirmed.content = applied.content = ready;
    return applied;
  }
}
