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
  private listeners = new Set<() => void>();
  subscribe(listener: () => void) { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; }
  notify() { for (const listener of this.listeners) listener(); }
  register(id: string, entry: SettingsDraft) { this.entries.set(id, entry); return () => { this.entries.delete(id); }; }
  dirty() { return [...this.entries.values()].filter(entry => entry.dirty()).sort((a, b) => (a.order ?? 0) - (b.order ?? 0)); }
  async settle() {
    await Promise.all([...this.entries.values()].map(entry => entry.settle()));
    // Form acknowledgments schedule React state. Observe them after its event batch commits.
    await new Promise<void>(resolve => setTimeout(resolve, 0));
  }
  async save() {
    await this.settle();
    for (const entry of this.dirty()) await entry.save();
    await this.settle();
    if (this.dirty().length) throw new Error("Some changes are still unsaved. Review them before leaving.");
  }
  async discard() { await this.settle(); for (const entry of this.dirty()) entry.discard(); }
}

/** What the main window answers when Quit asks about its unsaved work (KNEG-597, `quit.rs`). */
export type QuitAnswer = "quit" | "stay" | "asking";

/**
 * Quit from the tray asks the main window before it exits (KNEG-597). An edit
 * still waiting to save is saved, as a page switch saves it; one whose save
 * failed gets the same Unsaved changes question, which `ask` shows and answers.
 * `asking` goes first, so Quit shows the window and waits for the person.
 */
export async function answerQuit(
  registry: SettingsDraftRegistry,
  ask: () => Promise<boolean>,
  reply: (answer: QuitAnswer) => Promise<void>,
): Promise<void> {
  await registry.settle();
  if (registry.dirty().length) await reply("asking");
  await reply((await ask()) ? "quit" : "stay");
}
