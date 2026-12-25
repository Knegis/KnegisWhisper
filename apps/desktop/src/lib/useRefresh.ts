/**
 * The read-then-re-read pattern every view uses, lifted out of `App.tsx`.
 *
 * It is one small hook rather than a store because of what it already got
 * right: after any mutation it *re-reads from Rust* instead of updating local
 * state optimistically. That is why the hotkey row shows what was actually
 * registered rather than what was typed, and why "Use for dictation" reflects
 * the route the backend resolved rather than the one the click intended. A view
 * that keeps its own copy of backend state is a view that can disagree with it.
 *
 * `guard` is the other half: it clears the error, runs the mutation, re-reads
 * whether or not it worked, and puts any failure on screen. Nothing here
 * swallows an exception — a button that silently does nothing is the defect
 * this shape exists to prevent.
 */

import { refusalText } from "./refusal.js";
import { useCallback, useEffect, useState, useRef } from "react";

/** Turn anything thrown into something showable. */
export function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export type Refreshed<T> = {
  /** `null` until the first read completes. Distinct from an empty result. */
  data: T | null;
  error: string | null;
  refusal: string | null;
  /** Re-read. Safe to call from an event handler. */
  reload: () => Promise<void>;
  /** Run a mutation, then re-read. Failures land in `error`. */
  guard: (work: () => Promise<unknown>) => Promise<void>;
  /** Report a failure that was not a mutation, e.g. a search that threw. */
  fail: (e: unknown) => void;
  /** Clear the shown error without re-reading. */
  clearError: () => void;
};

/**
 * Read `load()` on mount, when an external refresh key changes and after every mutation.
 *
 * `load` must be memoised by the caller — `useCallback` with the dependencies
 * that actually change what it fetches. An inline lambda re-reads forever.
 */
export function useRefresh<T>(
  load: () => Promise<T>,
  refreshKey?: string,
  // Optional for independent reads. Merge only accepted generations so a
  // stale request cannot supply fallback values to a later refresh.
  merge?: (previous: T, next: T) => T,
): Refreshed<T> {
  const [data, setData] = useState<T | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ detail: string; refusal: string | null } | null>(null);

  const readGeneration = useRef(0);
  const mutationGeneration = useRef(0);
  const reload = useCallback(async () => {
    const generation = ++readGeneration.current;
    const mutation = mutationGeneration.current;
    try {
      const next = await load();
      if (generation === readGeneration.current && mutation === mutationGeneration.current) {
        setData(previous => previous !== null && merge ? merge(previous, next) : next);
        setReadError(null);
      }
    } catch (e) {
      if (generation === readGeneration.current && mutation === mutationGeneration.current) setReadError(message(e));
    }
  }, [load, merge]);

  useEffect(() => {
    void reload();
    return () => { readGeneration.current += 1; mutationGeneration.current += 1; };
  }, [reload, refreshKey]);

  const guard = useCallback(
    async (work: () => Promise<unknown>) => {
      const generation = ++mutationGeneration.current;
      readGeneration.current++;
      setFailure(null);
      try {
        await work();
        if (generation === mutationGeneration.current) await reload();
      } catch (e) {
        if (generation !== mutationGeneration.current) return;
        setFailure({ detail: message(e), refusal: refusalText(e) });
        // It may have failed half way, and it dropped any read under way.
        await reload();
      }
    },
    [reload],
  );

  const fail = useCallback((e: unknown) => setFailure({ detail: message(e), refusal: refusalText(e) }), []);
  const clearError = useCallback(() => { setFailure(null); setReadError(null); }, []);

  return { data, error: failure?.detail ?? readError, refusal: failure?.refusal ?? null, reload, guard, fail, clearError };
}
