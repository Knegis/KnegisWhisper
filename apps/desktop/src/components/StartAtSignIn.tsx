import { useEffect, useState } from "react";
import { getStartAtSignIn, setStartAtSignIn } from "../lib/ipc";
import { FailureLine } from "./FailureLine";

/**
 * Start KnegisWhisper when you sign in (KNEG-630).
 *
 * The switch shows the system's own entry, read when the screen opens and read
 * back after each change: Task Manager's Startup apps can turn it off too, and
 * the screen should say what will actually happen. Off until turned on.
 */
export function StartAtSignIn() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    let disposed = false;
    void getStartAtSignIn()
      .then((value) => { if (!disposed) setEnabled(value); })
      .catch((cause: unknown) => { if (!disposed) setProblem(String(cause)); });
    return () => { disposed = true; };
  }, []);

  const change = (next: boolean) => {
    setBusy(true);
    setProblem(null);
    void setStartAtSignIn(next)
      .then(setEnabled)
      .catch((cause: unknown) => setProblem(String(cause)))
      .finally(() => setBusy(false));
  };

  return (
    <section data-start-at-sign-in>
      <h2>start at sign-in</h2>
      <label className="switch-row">
        <span>Start KnegisWhisper when you sign in</span>
        <input
          type="checkbox"
          role="switch"
          checked={enabled ?? false}
          disabled={enabled === null || busy}
          onChange={(event) => change(event.currentTarget.checked)}
        />
      </label>
      <p className="muted">
        The shortcuts work only while KnegisWhisper is running. With this on, it starts in the tray
        when you sign in to this computer.
      </p>
      {problem ? (
        <FailureLine
          text={enabled === null ? "Couldn't read whether KnegisWhisper starts at sign-in." : "Couldn't change whether KnegisWhisper starts at sign-in."}
          detail={problem}
        />
      ) : null}
    </section>
  );
}
