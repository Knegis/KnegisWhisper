import type { ReactNode } from "react";
import { MeetingProgress } from "../components/MeetingProgress";
import { ProcessingDisclosure } from "../components/ProcessingDisclosure";
import { actionFor, describeActivity, groupActivity, labels, meetingLabels, type Group } from "../lib/activity";
import { sharingBytes, sharingStage } from "../lib/folderSharing";
import { interruptedMeta } from "../lib/interruptedNotice";
import { interruptedTitle } from "../lib/meetingView";
import type { Destination } from "../lib/navigationHistory";
import { processingFor } from "../lib/processing";
import { useActivity } from "../lib/useActivity";
import { RecoveryStatus, useRecordingRecovery } from "./meetings/MeetingHistory";
import "./activity.css";

type Visit = (target: Destination) => void;

const headings: Record<Group, string> = {
  attention: "Needs attention",
  running: "In progress",
  recent: "Recently finished",
};

function Row({ title, meta, children }: { title: string; meta: ReactNode; children: ReactNode }) {
  return <li className="activity-row">
    <div><strong>{title}</strong><div className="activity-meta">{meta}</div></div>
    <div className="activity-actions">{children}</div>
  </li>;
}

function updatedAt(value: string) {
  const utc = /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$/.test(value) ? value.replace(" ", "T") + "Z" : value;
  const date = new Date(utc);
  return Number.isNaN(date.getTime()) ? null : <time dateTime={date.toISOString()}>
    {date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}
  </time>;
}

export function Activity({ visit }: { visit: Visit }) {
  const { data, refresh, failed } = useActivity();
  const recovery = useRecordingRecovery(refresh);
  const retry = <button type="button" className="pill" onClick={() => void refresh()}>Refresh</button>;
  if (failed) return <div className="view"><div role="alert">Couldn’t load current activity. {retry}</div></div>;
  if (!data) return <p role="status">Checking Activity…</p>;
  const { recordings, snapshot, share, processing, warnings } = data;
  const { groups, sharing, meeting, count } = groupActivity(snapshot, recordings.length, share);
  const active = count("running");
  const needs = count("attention");
  const recent = count("recent");
  const current = snapshot.finalisation.progress;
  const result = recovery.recoveryOutcome;
  const now = new Date();
  return <div className="view activity-view">
    <div className="activity-overview">
      <span role="status" aria-atomic="true">{active} in progress · {needs} {needs === 1 ? "needs" : "need"} attention · {recent} recently finished</span>
      {retry}
    </div>
    {warnings.map(warning => <p role="alert" key={warning}>{warning}</p>)}
    <RecoveryStatus recovery={recovery} recoverable={recordings} />
    {result?.outcome === "saved" && <button className="pill" type="button"
      onClick={() => visit({ view: "notes", noteId: result.noteId })}>Open recovered note</button>}
    {active + needs + recent === 0 && !warnings.length && <div className="activity-empty">
      <h2>Nothing here yet</h2>
      <p>Imports, downloads, meetings and summaries will appear here.</p>
      <button type="button" className="pill" onClick={() => visit({ view: "notes-upload" })}>Import a recording</button>
    </div>}
    {(["attention", "running", "recent"] as const).map(group => count(group) > 0 &&
      <section key={group} aria-labelledby={`activity-${group}`}>
        <h2 className="section-label" id={`activity-${group}`}>{headings[group]}</h2>
        {recordings.length > 0 && group === "attention" && <div className="activity-recovery">
          <p>Recovery transcribes the saved audio on this computer.</p>
          <ProcessingDisclosure value={processingFor("meeting", processing, { name: "local speech model", audioLeavesDevice: false })} />
          {!processing && <p role="alert">Refresh to check automatic summary settings before recovering.</p>}
        </div>}
        <ul className="activity-list">
          {meeting === group && <Row title={current?.kind === "recovery" ? "Recovering a meeting" : meetingLabels[snapshot.meeting]}
            meta={current ? <MeetingProgress progress={current} /> : "Meeting controls are available in Meetings."}>
            <button type="button" className="pill" onClick={() => visit({ view: "meetings" })}>View meeting</button>
          </Row>}
          {group === "attention" && recordings.map(row => {
            const title = row.title || interruptedTitle(row.storageKey, now);
            const id = row.noteId;
            return <Row key={row.storageKey} title={title} meta={interruptedMeta(row)}>
              {id !== null && <button type="button" className="pill" aria-label={`Open note for ${title}`}
                onClick={() => visit({ view: "notes", noteId: id })}>Open note</button>}
              <button type="button" className="pill" aria-label={`Recover ${title}`}
                disabled={recovery.recoveringKey !== null || !processing}
                onClick={() => recovery.recover(row)}>Recover</button>
            </Row>;
          })}
          {sharing === group && share && <Row title={share.direction === "import" ? "Folder import" : "Folder export"}
            meta={sharingStage(share.stage) + (share.bytesProcessed > 0 ? " · " + sharingBytes(share.bytesProcessed) : "")}>
            <button type="button" className="pill" onClick={() => visit({ view: "notes" })}>View in Notes</button>
          </Row>}
          {groups[group].map(row => {
            const action = actionFor(row);
            const label = labels[row.kind];
            const title = row.title || label;
            return <Row key={row.kind + "/" + row.operation} title={title} meta={<>
              {row.title && label + " · "}{describeActivity(row)} {updatedAt(row.updatedAt)}
            </>}>
              {action && <button type="button" className="pill" aria-label={`${action.label} for ${title}`}
                onClick={() => visit(action.target)}>{action.label}</button>}
            </Row>;
          })}
        </ul>
      </section>
    )}
  </div>;
}
