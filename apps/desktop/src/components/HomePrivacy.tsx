import { useState } from "react";
import { getHomeTitlesHidden, setHomeTitlesHidden } from "../lib/ipc";
import { useRefresh } from "../lib/useRefresh";
import { useSettingsDraft } from "./SettingsDrafts";

/** Only show titles after a confirmed read. A failed write never reveals
 * anything. Navigation waits for this change like other privacy controls. */
export function useHomeTitles() {
  const { data, error, guard } = useRefresh(getHomeTitlesHidden);
  const [pending, setPending] = useState(false);
  const draft = useSettingsDraft({ label: "Home titles", dirty: false, save: async () => {}, discard: () => {} });
  async function change(hidden: boolean) {
    if (pending) return;
    setPending(true);
    try {
      await guard(() => draft.run(async () => {
        await setHomeTitlesHidden(hidden);
        if (await getHomeTitlesHidden() !== hidden) throw new Error("Couldn’t confirm the Home privacy setting.");
      }));
    } finally { setPending(false); }
  }
  return {
    hidden: pending || data !== false || error !== null,
    ready: data !== null && !error && !pending,
    busy: pending,
    confirmed: data,
    feedback: draft.feedback,
    change,
    problem: error ? <div role="alert" className="error">Couldn’t confirm the privacy setting. Titles are hidden here.{" "}
      <button type="button" className="pill" disabled={pending} onClick={() => void change(true)}>Save with titles hidden</button>
    </div> : null,
  };
}

export function HomePrivacy() {
  const titles = useHomeTitles();
  return <section data-surface="settings.privacy.home">
    <h2>screen sharing</h2>
    <label className="switch-row">
      <span>Hide titles on Home</span>
      <input type="checkbox" role="switch" aria-describedby="home-privacy-detail" checked={titles.hidden}
        disabled={!titles.ready} onChange={event => void titles.change(event.currentTarget.checked)} />
    </label>
    <p className="muted" id="home-privacy-detail">
      Hide recent note and calendar titles on Home. They also stay hidden while a meeting is recording.
      Other pages and notes you open can still appear in a screen share.
    </p>
    {titles.feedback}{titles.problem}
  </section>;
}
