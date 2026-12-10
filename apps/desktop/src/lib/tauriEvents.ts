/**
 * Listening to one backend event for as long as something wants it (KNEG-607, KNEG-608).
 *
 * Tauri's `listen` resolves after the effect that called it has returned, so a cleanup that only
 * calls the `unlisten` it was given does nothing when it runs first: the screen closes, or React
 * replays the effect in development, and the listener stays registered for good. The guard is a
 * flag the cleanup sets, which the subscription reads when it resolves. It used to be written out
 * by hand in each effect, and the copies that skipped it leaked.
 */

/** An `on<Event>` wrapper from `lib/ipc`: subscribe `handler`, resolving to its unlisten. */
export type Subscribe<T> = (handler: (payload: T) => void) => Promise<() => void>;

/**
 * Subscribe, and return a cleanup that works whenever it runs.
 *
 * After the cleanup, `handler` is not called again, even for an event already on its way, and the
 * listener is removed as soon as the subscription resolves, or at once if it already has. A
 * subscription that fails is reported to `onError`, unless the cleanup came first.
 */
export function listenUntilDisposed<T>(
  subscribe: Subscribe<T>,
  handler: (payload: T) => void,
  onError?: (cause: unknown) => void,
): () => void {
  let disposed = false;
  let unlisten: (() => void) | undefined;
  subscribe((payload) => {
    if (!disposed) handler(payload);
  }).then(
    (stop) => {
      if (disposed) stop();
      else unlisten = stop;
    },
    (cause: unknown) => {
      if (!disposed) onError?.(cause);
    },
  );
  return () => {
    disposed = true;
    unlisten?.();
    unlisten = undefined;
  };
}
