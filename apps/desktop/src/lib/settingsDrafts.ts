/** Only labels and operations are registered. Draft values stay inside their forms. */
export type SettingsDraft = {
  label: string;
  order?: number;
  dirty: () => boolean;
  settle: () => Promise<void>;
  save: () => Promise<void>;
  discard: () => void;
};
export class SettingsDraftRegistry {
  private entries = new Map<string, SettingsDraft>();
  private writes = new Set<Promise<void>>();
  private listeners = new Set<() => void>();
  subscribe(listener: () => void) { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; }
  notify() { for (const listener of this.listeners) listener(); }
  register(id: string, entry: SettingsDraft) { this.entries.set(id, entry); return () => { this.entries.delete(id); }; }
  dirty() { return [...this.entries.values()].filter(entry => entry.dirty()).sort((a, b) => (a.order ?? 0) - (b.order ?? 0)); }
  // An immediate preference write can start in an already-settled form while
  // a different form is still saving. Such writes have no dirty draft.
  trackWrite(write: Promise<void>) {
    this.writes.add(write);
    const finished = () => { this.writes.delete(write); };
    void write.then(finished, finished);
  }
  async settle() {
    await Promise.all([...this.entries.values()].map(entry => entry.settle()));
    do {
      await Promise.allSettled(this.writes);
      // Form acknowledgments schedule React state. Observe them after its event batch commits.
      await new Promise<void>(resolve => setTimeout(resolve, 0));
    } while (this.writes.size);
  }
  async save(signal?: AbortSignal) {
    await this.settle();
    for (const entry of this.dirty()) {
      signal?.throwIfAborted();
      await entry.save();
    }
    signal?.throwIfAborted();
    await this.settle();
    if (this.dirty().length) throw new Error("Some changes are still unsaved. Review them before leaving.");
  }
  async discard(signal?: AbortSignal) {
    await this.settle();
    signal?.throwIfAborted();
    for (const entry of this.dirty()) entry.discard();
  }
}

export class QuitWriteStalled extends Error {}

/** Bound the work before and after the question, never the person's time to decide. */
export async function waitForQuitWrite(work: (signal: AbortSignal) => Promise<void>): Promise<void> {
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stalled = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      // An in-flight write may finish. Don't let an abandoned action discard
      // a newer draft, submit the next form, or authorize a late exit.
      controller.abort();
      reject(new QuitWriteStalled());
    }, 15_000);
  });
  try { await Promise.race([work(controller.signal), stalled]); }
  finally { clearTimeout(timer); }
}

/** What the main window answers when Quit asks about its unsaved work (KNEG-597, `quit.rs`). */
export type QuitAnswer = "saving" | "stalled" | "quit" | "stay" | "asking";

/**
 * Acknowledge before touching the database. Even a form that looks clean can
 * have a pending write. If it stalls, hand the choice to the native dialog.
 * A late result must never open a question or authorize an exit.
 */
export async function answerQuit(
  registry: SettingsDraftRegistry,
  ask: () => Promise<boolean>,
  reply: (answer: QuitAnswer) => Promise<void>,
): Promise<void> {
  await reply("saving");
  let answer: QuitAnswer = "stalled";
  try {
    await waitForQuitWrite(() => registry.settle());
    if (registry.dirty().length) await reply("asking");
    answer = (await ask()) ? "quit" : "stay";
  } catch {
    // Keep the draft available if settling or opening the question failed.
  }
  await reply(answer);
}
