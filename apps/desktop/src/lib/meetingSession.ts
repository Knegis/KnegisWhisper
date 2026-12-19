import type { MeetingState } from "./ipc.js";
import { meetingIsLive } from "./labels.js";
import { ReadScope } from "./readScope.js";
import { listenUntilDisposed, type Subscribe } from "./tauriEvents.js";

type Session = { state: MeetingState; sessionId: string | null };
type Snapshot<T> = {
  status: T | null;
  state: MeetingState | null;
  receivedAt: number;
  revision: number;
  cycle: number;
  problem: string | null;
};

const empty = { status: null, state: null, receivedAt: 0, revision: 0, cycle: 0, problem: null };

/** One source per window. Events change the controls immediately. Only a
 * later status read can supply the associated identifiers and device details. */
export class MeetingSession<T extends Session> {
  #snapshot: Snapshot<T> = empty;
  #listeners = new Set<() => void>();
  #reads = new ReadScope();
  #dispose?: () => void;
  #lastId: string | null = null;
  #pending = false;
  #read: () => Promise<T>;
  #states: Subscribe<MeetingState>;
  #plans: Subscribe<void>;

  constructor(read: () => Promise<T>, states: Subscribe<MeetingState>, plans: Subscribe<void>) {
    this.#read = read;
    this.#states = states;
    this.#plans = plans;
  }

  get = () => this.#snapshot;

  subscribe = (notify: () => void) => {
    this.#listeners.add(notify);
    if (this.#listeners.size === 1) {
      // Read once now for a slow event bridge, then close the registration gap.
      const refresh = () => { void this.refresh(); };
      const failed = (cause: unknown) => this.#update({ problem: String(cause) });
      const stopStates = listenUntilDisposed(this.#states, state => {
        this.#enter(state, null);
        refresh();
      }, failed, refresh);
      const stopPlan = listenUntilDisposed(this.#plans, refresh, failed);
      this.#dispose = () => { stopStates(); stopPlan(); };
      refresh();
    }
    return () => {
      if (!this.#listeners.delete(notify) || this.#listeners.size > 0) return;
      this.#dispose?.();
      this.#reads.invalidate();
      this.#pending = false;
      this.#lastId = null;
      this.#snapshot = { ...empty, revision: this.#snapshot.revision, cycle: this.#snapshot.cycle + 1 };
    };
  };

  refresh = async (poll = false): Promise<void> => {
    if (!this.#listeners.size || (poll && this.#pending)) return;
    this.#pending = true;
    const valid = this.#reads.next();
    try {
      const status = await this.#read();
      if (valid()) this.#enter(status.state, status);
    } catch (cause) {
      if (valid()) this.#update({ problem: cause instanceof Error ? cause.message : String(cause) });
    } finally {
      if (valid()) this.#pending = false;
    }
  };

  #enter(state: MeetingState, status: T | null) {
    const previous = this.#snapshot;
    const live = meetingIsLive(state);
    const started = (state === "starting" && previous.state !== "starting")
      || (live && previous.state !== "starting" && (!previous.state || !meetingIsLive(previous.state)))
      || (live && !!status?.sessionId && !!this.#lastId && this.#lastId !== status.sessionId);
    if (started || state === "idle") this.#lastId = null;
    if (live && status?.sessionId) this.#lastId = status.sessionId;
    this.#update({
      cycle: previous.cycle + Number(started),
      state,
      ...(status ? { status, revision: previous.revision + 1, receivedAt: Date.now(), problem: null } : {}),
    });
  }

  #update(change: Partial<Snapshot<T>>) {
    this.#snapshot = { ...this.#snapshot, ...change };
    for (const notify of this.#listeners) notify();
  }
}
