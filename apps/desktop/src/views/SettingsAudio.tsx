import { useState } from "react";
import { LocalLanguagePicker } from "../components/LocalLanguagePicker";
import { useSettingsDraft } from "../components/SettingsDrafts";
import { languageNote } from "../lib/controlBar";
import { languagesApply, localEngine } from "../lib/dictationRoute";
import { getDictationRoute, getLocalDictationLanguages, getSherpaStatus, onLocalDictationLanguages,
  setInputDevice, setMeetingLanguage } from "../lib/ipc";
import { meetingPreferences, useProviderReview } from "../lib/meetingSetup";
import { meetingLanguageMenu, microphoneCheckLine } from "../lib/meetingView";
import { useMicrophone } from "../lib/useMicrophone";
import { useRefresh } from "../lib/useRefresh";
import { useTauriEvent } from "../lib/useTauriEvent";

export function SettingsMicrophone() {
  const draft = useSettingsDraft({ label: "Microphone", dirty: false, save: async () => {}, discard: () => {} });
  const [saving, setSaving] = useState(false);
  const { microphone, microphoneRefresh: read, checking, check, chooseMicrophone, testMicrophone } =
    useMicrophone(0, id => draft.run(() => setInputDevice(id), "device"));
  return <div className="view"><section>
    <h2>microphone</h2>
    <label className="row"><span className="row-label">Input device</span>
      <select value={read.data?.chosen ?? ""} disabled={!read.data || saving || checking} onChange={event => {
        setSaving(true);
        void chooseMicrophone(event.currentTarget.value).finally(() => setSaving(false));
      }}>
        {microphone.options.map(option => <option key={option.id} value={option.id}>{option.label}</option>)}
      </select>
    </label>
    <p className="muted">Dictation and meetings use this microphone from the next recording.</p>
    {microphone.missing && <p className="warn">Your saved microphone is disconnected. The system default will be used.</p>}
    {draft.feedback}
    {read.error && <p role="alert" className="error">{read.error}</p>}
    <div className="action-row">
      <button type="button" className="primary" disabled={!read.data || saving || checking} onClick={testMicrophone}>Test microphone</button>
      <button type="button" disabled={saving || checking} onClick={() => { read.clearError(); void read.reload(); }}>Refresh devices</button>
    </div>
    <p role="status">{checking ? "Speak for five seconds…" : check?.state === "done" ? microphoneCheckLine(check.result)
      : check?.state === "failed" ? check.error : "The five-second test stays on this computer."}</p>
  </section></div>;
}

async function loadLanguages() {
  const [route, sherpa, languages, meetings] = await Promise.all([
    getDictationRoute(), getSherpaStatus(), getLocalDictationLanguages(), meetingPreferences(),
  ]);
  return { route, languages, engine: localEngine(route, sherpa), meetings };
}

export function SettingsLanguages() {
  const { data, error, guard, reload } = useRefresh(loadLanguages);
  useTauriEvent(onLocalDictationLanguages, () => { void reload(); });
  const { selectedProvider } = useProviderReview(data?.meetings ?? null);
  const draft = useSettingsDraft({ label: "Meeting language", dirty: false, save: async () => {}, discard: () => {} });
  const [saving, setSaving] = useState(false);
  if (!data) return <p role="status">{error ?? "Checking language settings…"}{error && <button onClick={() => void reload()}>Retry</button>}</p>;
  const options = meetingLanguageMenu(data.meetings.language, selectedProvider);
  return <div className="view">
    <section>
      <h2>dictation and imports</h2>
      <LocalLanguagePicker disabled={!languagesApply(data.engine)} initial={data.languages}
        note={languageNote(data.engine, data.route, data.languages)} />
    </section>
    <section>
      <h2>meetings</h2>
      <label className="row"><span className="row-label">Language for new meetings</span>
        <select value={data.meetings.language.trim()} disabled={saving} onChange={event => {
          const code = event.currentTarget.value;
          setSaving(true);
          void guard(() => draft.run(() => setMeetingLanguage(code))).finally(() => setSaving(false));
        }}>
          {options.map(option => <option key={option.id} value={option.id} disabled={option.disabled}>{option.label}</option>)}
        </select>
      </label>
      {options[0]?.disabled && <p className="muted">{options[0].reason}</p>}
      <p className="muted">This changes the next meeting. An active recording keeps its own language.</p>
      {draft.feedback}
      {error && <p className="error" role="alert">{error}</p>}
    </section>
  </div>;
}
