import { useEffect } from "react";
import { listenUntilDisposed, type Subscribe } from "./tauriEvents";
import { useLatest } from "./useLatest";

/**
 * Call `handler` for each `subscribe` event while the component is mounted (KNEG-607).
 *
 * Subscribes once. `handler` is read as of the latest render, so it may use current props and
 * state without the listener being removed and added again each time they change. The cleanup is
 * safe to run before the subscription has resolved; see `listenUntilDisposed`.
 */
export function useTauriEvent<T>(
  subscribe: Subscribe<T>,
  handler: (payload: T) => void,
  onError?: (cause: unknown) => void,
): void {
  const latest = useLatest({ handler, onError });
  useEffect(
    () =>
      listenUntilDisposed(
        subscribe,
        (payload) => latest.current.handler(payload),
        (cause) => latest.current.onError?.(cause),
      ),
    [subscribe, latest],
  );
}
