import { useMemo, useState } from "react";
import type { SummaryState } from "../lib/ipc";
import { meetingRecap, type RecapItem } from "../lib/meetingRecap";
import "./recap.css";

function Items({ title, items, onSource }: {
  title: string; items: RecapItem[]; onSource: (row: number) => void;
}) {
  const [all, setAll] = useState(false);
  if (!items.length) return null;
  return <div className="recap-group">
    <h3>{title}</h3>
    <ul>{items.slice(0, all ? items.length : 4).map((item, index) =>
      <li key={index}>
        <span dir="auto">{item.text}</span>
        {item.owner || item.due ? <dl>
          {item.owner && <div><dt>Owner</dt><dd>{item.owner}</dd></div>}
          {item.due && <div><dt>Due</dt><dd>{item.due}</dd></div>}
        </dl> : null}
        <span className="recap-sources">{item.sources.map(({row, label}) =>
          <button key={row} type="button" className="recap-source" onClick={() => onSource(row)}
            aria-label={`Show transcript source ${label} for ${item.text.slice(0, 100)}`}>{label}</button>)}</span>
      </li>)}</ul>
    {items.length > 4 && <button type="button" className="pill" aria-expanded={all}
      onClick={() => setAll(!all)}>{all ? "Show fewer" : `Show all ${items.length}`}</button>}
  </div>;
}

export function RecapItems({ summary, onSource }: {
  summary: SummaryState; onSource: (row: number) => void;
}) {
  const items = useMemo(() => meetingRecap(summary), [summary]);
  if (summary.outdated || summary.legacy || !summary.content) return null;
  const empty = !items.decisions.length && !items.actions.length;
  return <div className="recap-items">
    <Items title="Decisions" items={items.decisions} onSource={onSource} />
    <Items title="Next steps" items={items.actions} onSource={onSource} />
    {items.incomplete || empty ? <p className="live-note">{items.incomplete || summary.edited
      ? "See the full summary in Notes for edits and items without source links."
      : "This summary lists no decisions or assigned next steps."}</p> : null}
  </div>;
}
