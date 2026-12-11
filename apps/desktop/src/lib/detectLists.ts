/**
 * The meeting-detection lists as Settings > Meetings edits them: one program name per line
 * (KNEG-635). Names are matched against the running program's filename without regard to case,
 * so they are compared that way here too.
 */
export type DetectListsText = { allow: string; block: string };

const same = (left: string, right: string) => left.trim().toLowerCase() === right.trim().toLowerCase();

/** The names in a list's text, one per line, blank lines left out. */
export function namesIn(text: string): string[] {
  return text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
}

/** Whether a list's text already names `name`. */
export function listNames(text: string, name: string): boolean {
  return namesIn(text).some((line) => same(line, name));
}

/**
 * Put `name` on one list and off the other: a program counted as a meeting is not also never
 * counted, and the other way round. Every other line stays as it was.
 */
export function placeName(lists: DetectListsText, name: string, into: keyof DetectListsText): DetectListsText {
  const without = (text: string) => namesIn(text).filter((line) => !same(line, name));
  const target = without(lists[into]);
  target.push(name.trim());
  const other = into === "allow" ? "block" : "allow";
  return { [into]: target.join("\n"), [other]: without(lists[other]).join("\n") } as DetectListsText;
}
