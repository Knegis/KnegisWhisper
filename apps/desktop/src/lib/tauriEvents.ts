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
 *
 * `onReady` runs once the listener is registered, which is when to read the current value: an event
 * between the read and the subscription cannot be missed that way. It is given `live`, which turns
 * false at the cleanup, so a slow read can tell that its answer is no longer wanted.
 */
export function listenUntilDisposed<T>(
  subscribe: Subscribe<T>,
  handler: (payload: T) => void,
  onError?: (cause: unknown) => void,
  onReady?: (live: () => boolean) => void,
): () => void {
  let disposed = false;
  let unlisten: (() => void) | undefined;
  const start = async () => {
    try {
      const stop = await subscribe((payload) => {
        if (!disposed) return handler(payload);
      });
      if (disposed) stop();
      else {
        unlisten = stop;
        onReady?.(() => !disposed);
      }
    } catch (cause) {
      if (!disposed) onError?.(cause);
    }
  };
  void start();
  return () => {
    disposed = true;
    unlisten?.();
    unlisten = undefined;
  };
}

/** One event and its handler, for `listenAllUntilDisposed`. */
export type Listener = (live: () => boolean) => Promise<() => void>;

export function listener<T>(subscribe: Subscribe<T>, handler: (payload: T) => void): Listener {
  return (live) => subscribe((payload) => {
    if (live()) return handler(payload);
  });
}

/**
 * `listenUntilDisposed` for a screen that needs several events before it reads: `onReady` runs once
 * every listener is registered. If one fails, the first failure is reported, `onReady` does not
 * run, and the others keep listening until the cleanup.
 */
export function listenAllUntilDisposed(
  listeners: readonly Listener[],
  onError?: (cause: unknown) => void,
  onReady?: (live: () => boolean) => void,
): () => void {
  let disposed = false;
  const live = () => !disposed;
  const stops: (() => void)[] = [];
  const start = async (listen: Listener) => {
    const stop = await listen(live);
    if (disposed) stop();
    else stops.push(stop);
  };
  void Promise.all(listeners.map(start))
    .then(() => { if (live()) onReady?.(live); })
    .catch((cause: unknown) => { if (live()) onError?.(cause); });
  return () => {
    disposed = true;
    stops.splice(0).forEach((stop) => stop());
  };
}
