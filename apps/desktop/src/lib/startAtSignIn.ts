/**
 * The state behind Settings > Shortcuts' Start at sign-in switch (KNEG-630).
 *
 * Plain, so `node --test` can drive it with promises that settle in any order.
 * Two things the screen got wrong before it lived here, both found by review:
 * a read on focus while a change was in flight made the change's failure
 * vanish, and a failed read stayed on screen after a later read worked,
 * relabelled as a failed change.
 */
export type SignInApi = {
  get: () => Promise<boolean>;
  set: (enabled: boolean) => Promise<boolean>;
};

export type SignInProblem = { kind: "read" | "change"; detail: string };

export type SignInState = {
  /** The system's entry as last read; null until the first read answers. */
  enabled: boolean | null;
  busy: boolean;
  problem: SignInProblem | null;
};

export class SignInSwitch {
  state: SignInState = { enabled: null, busy: false, problem: null };
  /** Only the latest read or change may set `enabled`. */
  private latest = 0;

  constructor(private readonly api: SignInApi, private readonly changed: (state: SignInState) => void) {}

  private update(patch: Partial<SignInState>) {
    this.state = { ...this.state, ...patch };
    this.changed(this.state);
  }

  /** Read the system's entry. Skipped while a change is in flight: its answer is read back. */
  async read(): Promise<void> {
    if (this.state.busy) return;
    const ticket = ++this.latest;
    try {
      const enabled = await this.api.get();
      if (ticket !== this.latest) return;
      // A read that works clears a read that failed, never a failed change.
      this.update({ enabled, problem: this.state.problem?.kind === "read" ? null : this.state.problem });
    } catch (cause) {
      if (ticket === this.latest) this.update({ problem: { kind: "read", detail: String(cause) } });
    }
  }

  /** Turn it on or off; the switch shows the state read back. A failure is always shown. */
  async change(enabled: boolean): Promise<void> {
    const ticket = ++this.latest;
    this.update({ busy: true, problem: null });
    try {
      const now = await this.api.set(enabled);
      if (ticket === this.latest) this.update({ enabled: now });
    } catch (cause) {
      this.update({ problem: { kind: "change", detail: String(cause) } });
    } finally {
      this.update({ busy: false });
    }
  }
}
