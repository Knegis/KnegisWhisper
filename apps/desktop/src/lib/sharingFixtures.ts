/** Browser-only invented sharing data, composed below the real IPC wrappers. */
import type { Commands } from "../generated/commands.js";
import type { Folder, Note } from "./ipc";
import type { ShareOptions, SharePreview, ShareStatus } from "../generated/sharing-types";

export function installSharingFixtures(): void {
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__;
  const original = internals.invoke.bind(internals);
  let status: ShareStatus | null = null;
  let sequence = 0;
  const begin = (options: ShareOptions | null) => {
      const preview = options === null ? { folderName: "Shared project", notes: [{ id: 0, title: "Project meeting Åäö", recordingBytes: 320044, recordingMissing: false, personalBytes: 125, summaryBytes: 200, transcriptBytes: 631, sourceBytes: 0, textBytes: 956 }], options: { personalNotes: true, summaries: true, transcripts: true, recordings: true }, totalBytes: 321000 } satisfies SharePreview : null;
      const operationId = `fixture-sharing-${++sequence}`;
      const slow = !preview && new URLSearchParams(window.location.search).has("sharingSlow");
      status = { operationId, direction: preview ? "import" : "export", stage: preview ? "awaiting-confirmation" : slow ? "copying" : "succeeded", bytesProcessed: 320044, preview, folderId: null, savedTo: preview || slow ? null : "C:\\Exports\\Project.knegis", error: null };
      if (options) status.preview = { folderName: "Fixture export", notes: [], options, totalBytes: 0 };
      if (slow) setTimeout(() => {
        if (status?.operationId === operationId && status.stage === "copying") status = { ...status, stage: "succeeded", savedTo: "C:\\Exports\\Project.knegis" };
      }, 4000);
      return status.operationId;
      };
  type Sharing = Pick<Commands, Extract<keyof Commands, `folder_share_${string}`>>;
  type Handlers = { [K in keyof Sharing]: (args: Sharing[K]["args"]) =>
    Promise<Sharing[K]["result"]> };
  const handlers: Handlers = {
    folder_share_status: async () => status,
    folder_share_preview: async args => {
      const folders = await original("folders_list") as Folder[];
      const folder = folders.find(value => value.id === args.folderId);
      const notes = await original("notes_list", { folderId: args.folderId }) as Note[];
      return { folderName: folder?.name ?? "Shared folder", notes: notes.map((note,index) => ({
          id: note.id, title: note.title, recordingBytes: 320044, recordingMissing: false,
          personalBytes: 125, summaryBytes: index === 0 ? 190 : 0, transcriptBytes: 310, sourceBytes: 0, textBytes: index === 0 ? 625 : 435,
        })), options: { personalNotes: false, summaries: true, transcripts: false, recordings: false }, totalBytes: notes.length * 321068 } satisfies SharePreview;
        },
    folder_share_export: async args => begin(args.options),
    folder_share_pick_import: async () => begin(null),
    folder_share_import: async args => {
      const folderId = await original("folder_create", { name: args.folderName }) as number;
      await original("notes_create", { request: { title: "Project meeting Åäö", content: "Invented shared personal notes", folderId, noteType: "personal" } });
      if (status) { status = { ...status, stage: "succeeded", folderId }; }
        },
    folder_share_cancel: async () => { if (status) status = { ...status, stage: "cancelled" }; },
    folder_share_dismiss: async () => { status = null; },
    folder_share_show_export: async () => {},
  };
  internals.invoke = async (command, args = {}) => {
    if (!command.startsWith("folder_share_")) return original(command, args);
    if (!Object.hasOwn(handlers, command)) throw Error("No sharing fixture for " + command);
    return Reflect.apply(handlers[command as keyof Sharing], undefined, [args]);
  };
}
