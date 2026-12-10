import { useEffect, useState } from "react";
import { getStartAtSignIn, setStartAtSignIn } from "../lib/ipc";
import { SignInSwitch, type SignInState } from "../lib/startAtSignIn";
import { FailureLine } from "./FailureLine";

/**
 * Start KnegisWhisper when you sign in (KNEG-630).
 *
 * The switch shows the system's own entry. It is read when the screen opens,
 * read back after each change, and read again whenever the dashboard comes back
 * into focus. Task Manager's Startup apps can turn it off too, and closing the
 * dashboard only hides it, so this screen can stay mounted for days.
 * Off until turned on. The ordering rules are `lib/startAtSignIn.ts`'s.
 */
export function StartAtSignIn() {
  const [state, setState] = useState<SignInState>({ enabled: null, busy: false, problem: null });
  const [control, setControl] = useState<SignInSwitch | null>(null);

  useEffect(() => {
    let disposed = false;
    const created = new SignInSwitch({ get: getStartAtSignIn, set: setStartAtSignIn }, (next) => { if (!disposed) setState(next); });
    setControl(created);
    const read = () => { void created.read(); };
    read();
    window.addEventListener("focus", read);
    return () => { disposed = true; window.removeEventListener("focus", read); };
  }, []);

  const { enabled, busy, problem } = state;
  return (
    <section data-start-at-sign-in>
      <h2>start at sign-in</h2>
      <label className="switch-row">
        <span>Start KnegisWhisper when you sign in</span>
        <input
          type="checkbox"
          role="switch"
          checked={enabled ?? false}
          disabled={enabled === null || busy || control === null}
          onChange={(event) => { void control?.change(event.currentTarget.checked); }}
        />
      </label>
      <p className="muted">
        The shortcuts work only while KnegisWhisper is running. With this on, it opens when you
        sign in to this computer, as it does when you start it yourself.
      </p>
      {problem ? (
        <FailureLine
          text={problem.kind === "read" ? "Couldn't read whether KnegisWhisper starts at sign-in." : "Couldn't change whether KnegisWhisper starts at sign-in."}
          detail={problem.detail}
        />
      ) : null}
    </section>
  );
}
