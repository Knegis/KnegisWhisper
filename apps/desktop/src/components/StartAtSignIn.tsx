import { useEffect, useRef, useState } from "react";
import { getStartAtSignIn, setStartAtSignIn } from "../lib/ipc";
import { FailureLine } from "./FailureLine";

/**
 * Start KnegisWhisper when you sign in (KNEG-630).
 *
 * The switch shows the system's own entry. It is read when the screen opens,
 * read back after each change, and read again whenever the dashboard comes back
 * into focus. Task Manager's Startup apps can turn it off too, and closing the
 * dashboard only hides it, so this screen can stay mounted for days.
 * Off until turned on.
 */
export function StartAtSignIn() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // Each read or change takes a number; only the latest may set the switch, so
  // a read that started before a change can't put the old state back.
  const latest = useRef(0);

  useEffect(() => {
    let disposed = false;
    const read = () => {
      const ticket = ++latest.current;
      void getStartAtSignIn()
        .then((value) => { if (!disposed && ticket === latest.current) setEnabled(value); })
        .catch((cause: unknown) => { if (!disposed && ticket === latest.current) setProblem(String(cause)); });
    };
    read();
    window.addEventListener("focus", read);
    return () => { disposed = true; window.removeEventListener("focus", read); };
  }, []);

  const change = (next: boolean) => {
    const ticket = ++latest.current;
    setBusy(true);
    setProblem(null);
    void setStartAtSignIn(next)
      .then((value) => { if (ticket === latest.current) setEnabled(value); })
      .catch((cause: unknown) => { if (ticket === latest.current) setProblem(String(cause)); })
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
        The shortcuts work only while KnegisWhisper is running. With this on, it opens when you
        sign in to this computer, as it does when you start it yourself.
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
