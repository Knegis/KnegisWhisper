import type { Disclosure } from "../lib/processing";
import { Icon } from "./Icon";

export function ProcessingDisclosure({ value }: { value: Disclosure }) {
  return <div className="processing-route" data-mode={value.mode}>
    <strong><Icon name="lock" size={15} />{value.mode}</strong>
    <ul className="control-privacy">
      {value.lines.map(line => <li key={line}>{line}</li>)}
    </ul>
  </div>;
}
