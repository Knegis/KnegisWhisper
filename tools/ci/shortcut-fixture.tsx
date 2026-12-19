// Bundled for an isolated, offscreen WebView only. No OS keyboard events.
import { createRoot } from "react-dom/client";
import { ShortcutRecorder } from "../../apps/desktop/src/components/ShortcutRecorder";

export async function recordShortcut() {
  const wait = async (condition: () => boolean) => {
    const until = Date.now() + 8_000;
    while (!condition()) {
      if (Date.now() > until) throw Error("Shortcut recorder did not respond");
      await new Promise(resolve => setTimeout(resolve, 30));
    }
  };
  const host = document.body.appendChild(document.createElement("section"));
  const root = createRoot(host);
  let busy = false;
  let error = "";
  let value = "";
  try {
    root.render(<ShortcutRecorder disabled={false} sided={false}
      onCaptured={text => { value = text; }} onError={text => { error = text; }} onBusy={state => { busy = state; }} />);
    await wait(() => !!host.querySelector("button"));
    host.querySelector("button")!.click();
    await wait(() => !!error || busy && host.textContent!.includes("Press your shortcut"));
    if (error) throw Error(error);
    const chord = ["ControlLeft", "ShiftRight", "KeyK"];
    for (const code of chord) window.dispatchEvent(new KeyboardEvent("keydown", { code }));
    for (const code of chord.reverse()) window.dispatchEvent(new KeyboardEvent("keyup", { code }));
    await wait(() => !!error || !!value && !busy);
    if (error) throw Error(error);
    return value;
  } finally {
    root.unmount();
  }
}
