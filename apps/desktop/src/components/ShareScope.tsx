import type { ShareOptions, SharePreview } from "../generated/sharing-types";
import { contentChoices, includedBytes, presetOf, presets, sharingBytes, type sharingSelection } from "../lib/folderSharing";

type Props = {
  preview: SharePreview;
  options: ShareOptions;
  pending: boolean;
  selection: ReturnType<typeof sharingSelection>;
  selected: ReadonlySet<number>;
  setSelected: (ids: Set<number>) => void;
  setOptions: (options: ShareOptions) => void;
};

export function ShareScope({ preview, options, selection, pending, selected, setOptions, setSelected }: Props) {
  const preset = presetOf(options);
  const { ids, eligible, bytes, missing, skipped, contents, effective } = selection;
  const empty = preview.notes.length === 0;
  return (
    <>
      <h3>{preview.folderName}</h3>
      <div className="folder-sharing-presets" role="group" aria-label="Sharing preset">
        {Object.entries(presets).map(([name, value]) => (
          <button type="button" key={name} disabled={pending} aria-pressed={preset === name}
            onClick={() => setOptions(value)}>{name}</button>
        ))}
      </div>
      <fieldset disabled={pending}>
        <legend>include</legend>
        {contentChoices.map(([key, label]) => (
          <label key={key}>
            <input type="checkbox" checked={options[key]}
              onChange={event => setOptions({ ...options, [key]: event.target.checked })} />
            {label}
          </label>
        ))}
      </fieldset>
      <div className="folder-sharing-count" role="status">
        <p>{ids.length} of {preview.notes.length} {preview.notes.length === 1 ? "note" : "notes"} · approximately {sharingBytes(bytes)}</p>
        {contents.length > 0 && <p>{contents.join(" · ")}</p>}
        {effective.transcripts && <p>Recipients can restore earlier speaker labels in shared transcripts, including names.</p>}
        {(effective.personalNotes || effective.recordings) &&
          <p className="sharing-private">This copy includes {[effective.personalNotes && "personal notes", effective.recordings && "recordings"].filter(Boolean).join(" and ")}.</p>}
      </div>
      {empty ? <p>This folder is empty. Add a note before sharing.</p>
        : !Object.values(options).some(Boolean) ? <p>Select at least one type of content.</p>
        : skipped > 0 && <p>{skipped} {skipped === 1 ? "note" : "notes"} skipped {preset === "Summary only"
          ? "because there’s no summary. Choose Standard to include available transcripts."
          : "because there’s no matching content."}</p>}
      {eligible.size > 0 && !ids.length && <p>Select at least one note to share.</p>}
      {!options.transcripts && options.summaries && <p>Summary source links will be removed because transcripts aren’t included.</p>}
      {options.transcripts && options.summaries && <p>Transcripts include the source text linked to summaries.</p>}
      <div className="folder-sharing-selection">
        <button type="button" disabled={pending || !eligible.size} onClick={() => setSelected(new Set(preview.notes.map(note => note.id)))}>Select all</button>
        <button type="button" disabled={pending || !ids.length} onClick={() => setSelected(new Set())}>Select none</button>
      </div>
      <div className="folder-sharing-notes">
        {preview.notes.map(note => {
          const included = eligible.has(note.id);
          return <label key={note.id}>
            <input type="checkbox" disabled={pending || !included} checked={included && selected.has(note.id)}
              onChange={event => {
                const next = new Set(selected);
                if (event.target.checked) next.add(note.id);
                else next.delete(note.id);
                setSelected(next);
              }} />
            <span>{note.title || "Untitled note"}
              {!included && <small>{preset === "Summary only" ? "No summary" : "No matching content"}</small>}
              {options.recordings && note.recordingMissing && <small>Recording unavailable</small>}
            </span>
            <span>{included ? sharingBytes(includedBytes(note, options)) : "Skipped"}</span>
          </label>;
        })}
      </div>
      <p>Titles, dates and participant names are included. This file has no password protection.</p>
      {missing && <p role="alert">A selected recording is unavailable. Restore it, exclude its note, or uncheck Recordings.</p>}
    </>
  );
}
