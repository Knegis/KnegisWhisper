import { useState } from "react";
import type { Diagnostics } from "../lib/ipc";
import { supportText } from "../lib/supportText";
import { Row } from "./Row";

type Props = {
  diagnostics: Diagnostics | null;
  failed: boolean;
  refresh: () => void;
};

export function DiagnosticHelp({ diagnostics, failed, refresh }: Props) {
  const [copy, setCopy] = useState<{ report: string; ok: boolean } | null>(null);
  const recent = diagnostics?.recent ?? [];
  const report = diagnostics && supportText(diagnostics);
  const retry = () => { setCopy(null); refresh(); };
  return <section aria-label="Recent problems">
    <h2>recent problems</h2>
    {failed ? <p role="alert">Couldn’t read recent problems. <button type="button" onClick={retry}>Retry</button></p> :
      !diagnostics ? <p role="status">Checking recent problems…</p> : <>
        <Row label="This session" value={recent.length ? "Latest reports, newest first" : "No problems reported"}
          detail={recent.length ? "Earlier problems may be resolved. These references clear when you quit." : undefined}>
          <button type="button" className="secondary" onClick={retry}>Refresh reports</button>
        </Row>
        {recent.map(entry => <Row key={entry.reference} label={entry.code}
          value={entry.problem} detail={entry.action}>
          <span className="row-code">Reference {entry.reference.slice(0, 10)}</span>
        </Row>)}
        {report && <Row label="Support" value="Version, platform, codes and references only"
          detail="Copy replaces the clipboard. Nothing is sent.">
          <details>
            <summary>Preview support details</summary>
            <pre className="support-preview" tabIndex={0}>{report}</pre>
          </details>
          <button type="button" onClick={async () => {
            try {
              await navigator.clipboard.writeText(report);
              setCopy({ report, ok: true });
            } catch {
              setCopy({ report, ok: false });
            }
          }}>Copy support details</button>
          {copy?.report === report && <p role="status">{copy.ok ? "Support details copied." : "Open the preview and select the details to copy manually."}</p>}
        </Row>}
      </>}
  </section>;
}
