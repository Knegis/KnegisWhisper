import type { TranscriptPage, TranscriptRow } from "../generated/ipc-types.js";

/** Keep the rows' global indices and share dictionary strings between rows. */
export async function readTranscriptPages(
  load: (continuation: string | null) => Promise<TranscriptPage>,
  active: () => boolean = () => true,
): Promise<TranscriptRow[]> {
  const result: TranscriptRow[] = [];
  let continuation: string | null = null;
  do {
    if (!active()) return [];
    const page: TranscriptPage = await load(continuation);
    if (!active()) return [];
    if (page.rows.length > 256 || page.speakers.length > page.rows.length
      || result.length + page.rows.length > 65536 || (page.continuation !== null && page.rows.length === 0)) {
      throw new Error("Invalid transcript page.");
    }
    for (const row of page.rows) {
      const label = row.speaker === null ? null : page.speakers[row.speaker];
      if (row.index !== result.length || label === undefined) throw new Error("Invalid transcript row.");
      result.push({ ...row, speaker: label?.name ?? null, speakerId: label?.id ?? null });
    }
    continuation = page.continuation;
  } while (continuation !== null);
  return result;
}
