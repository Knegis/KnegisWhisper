# Meeting summaries

Implemented on 2026-09-20. Tracking: [KNEG-278](https://linear.app/axelalbertkarlsson/issue/KNEG-278/implement-editable-meeting-summaries-with-durable-generation-and), child of the OpenWhispr recommendations (KNEG-275). Committed and pushed as `c04491a`; release validation remains outstanding.

## Use

In Settings > Cleanup & summaries > Meeting summaries, select a provider/model and save.
Unsaved changes are identified beside the form. Leaving via navigation or Return to note offers
Save changes, Discard changes or Stay. A failed write keeps the draft; edits made during a save
remain pending. Settings retain their existing immediate, blur and explicit save conventions.
Automatic generation is off by default. Enable it to summarise newly saved meetings
and completed audio/video imports, including imports submitted through the local API.
Turning it off cancels queued automatic jobs; already-running jobs have a Cancel action.
Older notes can use Generate summary without enabling automatic generation.

When saved configuration is incomplete, a note offers **Set up summaries** instead
of queueing a request that cannot work (KNEG-399). It opens the summary settings form;
**Return to note** restores the same note and focuses its summary action. Missing keys
or local model assets have links to their setup pages. Returning never generates a
summary automatically. Installed local models can be started by the worker, so a
stopped model does not require setup again. Readiness describes configuration, not
successful provider authentication or model quality.

Generation reports Queued, Preparing transcript, Summarising transcript, Combining
summary and Saving summary from its durable job state. Part counts reflect actual
worker steps, including saved steps on retry; they are not an ETA or percentage.
Failed, interrupted and cancelled jobs keep their explicit states and recovery actions.

The Notes tab shows personal notes followed by a separate AI summary section. Summaries cover overview, decisions,
actual commitments and unresolved questions, omitting empty sections. The default
language follows the meeting; Swedish and English can be explicitly selected.
Timestamp links open the Transcript tab, select the supporting row and use existing recording
playback when retained audio is available. References are navigation aids, not proof
that a model's claim is correct. Generated Markdown is escaped before rendering.

Summary edits autosave independently, and what is stored is the latest text the editor
shows (plan 1 T2). An undo is saved like any other edit, and going back to the stored text
before the autosave fires cancels the queued save; until 2026-12-13 the undone edit was saved
anyway (review finding X-5). A save replies with exactly the text and revision it committed.
If a reply is lost, the next save reads the summary back first. It settles when storage
already holds the latest text, writes the latest text when storage holds this pane's last
attempt or is unchanged, and otherwise keeps the draft with a conflict shown. When the
read-back finds exactly the attempted text at the next revision, the pane counts it as its
own write, even if another editor saved identical text at that moment (owner decision D4,
2026-12-13). A save refused because the summary changed elsewhere is not a lost reply: the
draft stays, with "The summary changed elsewhere since your last save", and nothing is
written until Retry save, which reads the summary again and saves the draft over it, or
Discard. The editor's own form of the stored Markdown is no change: it ends the text with a
newline the stored text may lack, and after an edit an undo can come back with an extra
trailing blank line. Undoing back to it saves nothing, and an undo after a save writes back
the exact stored text. A summary refresh that began before an edit or a save is dropped, so
it can't bring back older text.

Regeneration asks before replacing edited or
imported summaries and keeps the old content until successful. Copy, Export Markdown
and Export text apply to the summary. Transcript changes mark a summary outdated and
disable its old source links, and so do changes to the note's people, which can be
edited since KNEG-362. Only a summary being made when the people change is stopped,
with "Generation stopped because the note, summary or job changed." under Retry
summary; the retry starts over, since its saved progress was for the old people. A
summary still queued -- the automatic one queued when a meeting is saved, which is when
people get added -- takes the note's people as they are when it starts, keeping its
saved progress only if they are unchanged. The speakers' names count the same way
(KNEG-605): a summary names the speakers as they were named when it was made, so
renaming one, naming one or removing a name marks a finished summary outdated, stops
one being made, and is taken by a queued one when it starts. Until 2026-12-09 a rename
left the old name in a summary that still read as current: the automatic summary is
queued when a meeting's speaker labels settle, usually before anyone renames a speaker.
A summary made before then keeps no names, and is not judged by them. Imported legacy
summaries remain editable.

The model is told the note's people as spelling help: their display names,
comma-separated and at most 256 characters, and never an email address (KNEG-362). A
name holding an `@` is taken for an address and left out.

## Implementation

- `crates/notes-core/src/summary.rs`: durable job/state operations, optimistic revisions,
  source snapshots/hash, editing, retry, cancellation and guarded final writes.
- `crates/storage/migrations/0005_meeting_summaries.sql`: summary metadata and jobs,
  with cascading note deletion. Prose uses existing `notes.enhanced_content` and FTS.
- `crates/notes-core/src/notes.rs`: schedule inside the final note-save transaction.
  Foreign OpenWhispr database imports do not trigger automatic generation.
- `crates/reasoning-core/src/summary.rs`: evidence IDs, bounded Unicode-safe chunks,
  structured-output validation, language aggregation and Markdown formatting.
- `apps/desktop/src-tauri/src/summaries.rs`: one desktop-owned sequential worker,
  cancellation/invalidation, checkpoint reuse, provider routing and native exports.
- `SummaryPane.tsx`, `SummarySettingsPanel.tsx`: separate settings, autosave and actions.
  `lib/summarySave.ts` decides what each summary save writes and how it judges the reply;
  `summary::edit_and_state` replies from inside the edit's own transaction, and
  `summary::state` reads in one transaction (plan 1 T2).

The prompt also asks for topics: the subjects discussed, in order, each a title of at most six
words and the source ID of the row where it starts (KNEG-449, `prompt_version` 3). A topic that
names no cited row, has no title or repeats a start is dropped, never failing the summary, since
topics only name transcript sections. Combining joins the parts' topics in code rather than
asking the model, and a subject that runs across a part boundary keeps its first start. They are
stored with the summary (`topics_json`, migration 0021) as titles and row indices; shared-folder
packages do not carry them.

Long transcripts are extracted in bounded sections, then combined pairwise until one
summary remains. Completed extracts are persisted. Queued work survives restart;
processing jobs become Interrupted and require explicit Retry. Checkpoints are reused
only with unchanged settings and source. Stale or cancelled results cannot overwrite
newer edits, changed sources or deleted notes. Moving a note to Trash cancels a summary
queued or being made for it, and a note in Trash can't be summarized until it is restored
(KNEG-401). A failed summary never rolls back the saved transcript, note or recording.

Summary requests have a separate 600-second timeout per request. Empty, refused,
truncated, invalid-JSON and unknown-source responses fail visibly without automatic
request replay or provider fallback. An optional JSON code fence is accepted; malformed
JSON is not repaired. Error messages omit raw provider bodies and transcript content.
The saved setting contains no provider credential; existing credential storage is used.

Local generation uses installed models only and caps context at the runtime's 8,192
tokens. A shared request lease excludes cleanup/model switching/idle shutdown while
inference is active and restores the preceding local model after summary use. Local
health checks now wait for a successful response instead of accepting loading-time
HTTP 503 as readiness. If no local model was previously running, the summary model
is unloaded before releasing the request lease. Cloud and enterprise routes reuse the existing transports and
network policy. No generation API/CLI/MCP endpoint, custom templates or version history
was added.

A local model is asked to answer without reasoning first, because its reasoning counts
against the 2,048 tokens a summary may use. GPT-OSS 20B and LFM2.5 8B MoE can't do that,
so they get 1,024 tokens more.

## Verification

Passed locally:

- `cargo test --workspace --lib` before the final small readiness/parser changes;
  affected crate tests repeated afterward.
- Notes-core tests cover automatic/manual scheduling, atomic import failure, checkpoint
  recovery, deduplication, edited-summary protection, stale results, deletion and FTS.
- Reasoning tests cover Unicode chunk boundaries, invalid references, no-substance
  output, code-fenced JSON, refusal and truncation. Sidecar readiness regression checks
  both 503 and 200 responses while preserving generic listener-health behavior.
- Desktop TypeScript check/production build and all 24 frontend tests.
- Plan 1 T2 (2026-12-13): `summary::tests` cover the edit's reply while another writer
  waits and a state read from one snapshot; `apps/desktop/tests/summarySave.test.ts`
  covers the save decisions; `tools/visual-check/summary-undo.mjs` drives the pane in
  headless Edge with held timers and replies (15 cases, dev fixtures). The real-app undo
  case in `summary-smoke.mjs` was added then but not run. The mounted-editor tests the plan
  puts in T10a wait for that task.
- Clippy with warnings denied; settings, command-grant and capability audits.
- Native Windows WebView2 in a disposable profile with a synthetic HTTP provider:
  automatic generation, long-transcript hierarchical requests, separate persistence,
  edited-summary protection on failure, cancellation, timestamp display and source-row
  selection. Native editor changes also persisted through an immediate window-close
  request, verified by reading the saved database afterward. Reproducible probe: `tools/visual-check/summary-smoke.mjs --isolated-profile`.
  This probe creates synthetic notes and changes settings; never use a real user profile.

Real installed Qwen2.5 1.5B inference was exercised with a short synthetic Swedish
meeting. It demonstrated local transport, but omitted commitments/decisions and once
returned English prose marked as Swedish. Other attempts failed structured-output
validation and correctly left the saved note untouched. Structured validation cannot establish
factual completeness or correct language. This model is not a validated recommendation
for meeting summaries. No real meeting accuracy claim is made.

Still open under KNEG-278: quality evaluation on representative Swedish/English
meetings and a suitable model, a credentialed BYOK round trip, retained-audio source
playback and native save-dialog export. The isolated
profile has no cloud credentials. Automated storage/flow checks do not establish these
product behaviors. macOS/Linux native execution and release/hosted CI were not tested.
