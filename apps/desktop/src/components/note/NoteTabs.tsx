import { TAB_LABELS, TABS, type Tab } from "./useNoteLayout";

export function NoteTabs({ noteId, active, shown, onChange }: {
  noteId: number;
  active: Tab;
  shown: readonly Tab[];
  onChange: (tab: Tab, focus?: boolean) => void;
}) {
  return (
    <div className="summary-tabs note-tabs" role="tablist" aria-label="Note view">
      {TABS.map(value => <button key={value} id={`note-${noteId}-tab-${value}`} type="button" role="tab" hidden={!shown.includes(value)}
        aria-controls={`note-${noteId}-panel-${value}`} aria-selected={active === value} tabIndex={active === value ? 0 : -1}
        onClick={() => { onChange(value); }} onKeyDown={event => {
          if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
          event.preventDefault();
          // Over the tabs on screen: a wide window's hidden Transcript tab is skipped, not landed on.
          const at = shown.indexOf(value);
          const next = event.key === "Home" ? 0 : event.key === "End" ? shown.length - 1 : (at + (event.key === "ArrowRight" ? 1 : shown.length - 1)) % shown.length;
          onChange(shown[next]!, true);
        }}>{TAB_LABELS[value]}</button>)}
    </div>
  );
}
