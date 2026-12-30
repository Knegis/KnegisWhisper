# Notes workspace

Implemented on 2026-09-22 for [KNEG-297](https://linear.app/axelalbertkarlsson/issue/KNEG-297).
Recording-time personal notes followed in
[KNEG-298](https://linear.app/axelalbertkarlsson/issue/KNEG-298) and
[KNEG-300](https://linear.app/axelalbertkarlsson/issue/KNEG-300). Release
validation remains open.

## Using Notes

### Sharing a folder

Use a folder's **…** actions button or context menu and choose **Share folder…**.
**Summary only** is the default. Choose which notes to share and whether to include
transcripts, personal notes or recordings. Recipients of a transcript can restore
earlier speaker labels, including names. Save the `.knegis` file and send it through
your usual file-transfer channel. Later edits stay local. Packages have no password
protection.

The recipient chooses **Import**, then **Shared folder…**, checks the preview and folder name,
then imports a separate, editable local copy. Existing notes stay intact. A duplicate
folder name gets a numbered suffix; importing again creates another copy. Included
recordings play against their transcripts, without retranscription or summary calls.
When transcripts are excluded, summary source links are removed.

Cancel stops unfinished work; **Keep working** allows navigation while processing.
Return to Notes to see progress. See [folder sharing](FOLDER_SHARING_DESIGN.md) for
format limits, recovery behavior and validation commands.

### Editing notes

The library — folders, notes and search — is the list panel on the left, beside the
open note. Coming back to Notes from another page reopens the note that was open, until the
app closes; the first visit, or one after that note was deleted or moved to Trash, opens the
most recently edited note. The title is a separate autosaved text field above **Notes / Transcript /
Replay**.
Notes opens by default, with personal Markdown notes first and an independently
editable AI summary below. An empty personal note offers **Start from transcript**;
this copies literal speech and available speaker labels without changing the source.

Transcript shows the stored transcript line by line, grouped into speaker turns and, when it
spans more than one time block, into collapsible time sections, under a header that stays in
view as it scrolls (KNEG-448). A section is 5 minutes of a transcript up to an hour long, 10
minutes up to three hours and 15 beyond, headed by its range ("5:00 – 10:00") and how many
lines it has; a transcript inside one block has no section headers. When the note's summary
named topics, the sections are those topics instead, each from the line its topic starts on,
headed by the topic's title (KNEG-449). Only a summary a model made, not edited since and not
out of date, lends its topics; topics that do not fit the lines are not guessed at, and the time
blocks stay. A turn is one speaker's run
of lines under a square marker, the name and when the turn starts. Another speaker, a new
section or a pause of a minute or more starts a new turn, and a timed line with no speaker
stands alone. A line with no time is muted, never selected or played, and stays in the turn
before it unless another speaker said it, when it starts a turn of that speaker's. A speaker
known by a diarisation label has a name that is a button: it opens the rename form under that
turn.

The title bar's search finds notes by their words: titles, notes, transcript lines and the names
given to speakers. With **search by meaning** on (Settings > Local text models; off by default, and
it needs its 635 MB model installed), it also lists, under "Closest in meaning", the transcript lines
nearest in meaning to what was typed, up to five and at most two from one note, leaving out lines the
words already found (KNEG-73). A model on this computer reads each line once; the index keeps a list
of numbers per line and a hash of its text, never the words, and a line edited since is read again.
Notes in Trash are neither read nor found.

The popup says when search by meaning isn't part of the results:

* **While it is off**, a line under the results says so and opens Settings > Local text models
  (KNEG-634). The setting is read once each time the popup opens. The switch stays with its
  model, which it does nothing without.
* **If a meaning search fails**, a line says "Closest in meaning unavailable", with the reason
  (KNEG-633). The word results stay. A failure used to read as nothing similar found.

`tools/visual-check/meaning-search-notes.mjs` covers both lines, and their absence while search by
meaning works.

With a recording, pressing a line, or Enter or Space on it, selects that line alone and plays
from it to the end; on a note without one, a press only selects. Pressing the selected line
plays it again rather than deselecting it. With Shift, a press or Enter selects every line from
the last one chosen to this one and plays nothing, and with two or more selected the card offers
**Play selection**, which stops at the last one's end, and **Clear**, which deselects them and
leaves focus on the Follow chip. Clear is also available for a single selected line, alongside
the current speaker. Escape while focus is on a line clears any selection. Dragging over a line's text to copy it plays nothing, and a double-click plays only on its
first click. The lines are one tab stop across them, plus one word of the line holding
it when that line is drawn word by word (the first, until the arrow keys move along its words).
The stop is the line that last had focus, else the one a selection started from, else the line
the player is at, playing or paused, so Tab into the transcript lands where the recording is.
The arrow keys, Home and End move between the lines, including untimed lines with a speaker,
and skip closed sections. F2 renames the focused line's speaker; speaker names also remain
clickable, without adding a Tab stop for every turn. Closing Rename returns focus to the line.

**Change speaker** (KNEG-578) moves selected lines to another speaker in the note or to
someone new. Select lines and use the button beside Find, or press Shift+F2 on a line.
F2 alone still renames the speaker everywhere. When all the selected lines belong to
one speaker, choose **Every line** to merge that speaker with another. The selection
stays in place and focus returns to a transcript line.

For example, the fictional meeting below has three lines by Bodil under Jonas's name.
Select those lines, type Bodil's name and choose **Move 3 lines**. The other lines
stay with Jonas. Selecting a different line resets **Every line** to the new selection.

| Before moving the lines | After moving the lines |
| --- | --- |
| [![Three lines selected under Jonas with the correction form open](assets/change-speaker-before.png)](assets/change-speaker-before.png) | [![The three selected lines now belong to Bodil Ek](assets/change-speaker-after.png)](assets/change-speaker-after.png) |

**Use the detected speaker** restores the earlier attribution. If speaker analysis runs
again, it keeps manual corrections and updates the detected speaker available to restore.
Replacing the entire transcript through Re-transcribe discards the old line assignments
after confirmation. A correction invalidates a pending replacement.

Search and exports use the corrected speaker. A shared transcript carries both the
correction and the attribution needed for Restore. Sharing still starts with summaries
only. A saved summary is marked out of date until regenerated or the original source
is restored. Known Voices skips mixed samples for enrollment and matching.

Moves are blocked while speaker analysis or whole-recording transcription is pending.
Restore a trashed note before editing. If the selected text or speaker has changed,
review the current lines before trying again. A move keeps each line intact so that
summary source links still point to the same words.

Playback, seeking and skip controls are disabled until the recording's metadata is usable and
again if the recording fails to load. Transcript playback requests cannot advance a failed player's clock.

The player is a card: floating over the foot of the transcript column in a wide window, and in
a narrower one held below the transcript at the foot of the note, where it shows on the Transcript tab from the start
and on Notes once something has played. While the transcript is on screen, the card names who
is speaking (the last line to have started) and carries the **Follow** chip, on as each note
opens. While Follow is on, a line that starts playing outside the part of the transcript
between its header and the card is centred, its section opened first when it is closed; while
the recording is paused nothing follows. While Follow is on, the transcript coming on screen
(the Transcript tab opened, the layout switched) also brings back the line the player is at,
playing or paused, when it is out of view, unless a search hit or a summary reference is being
shown. The person moving the transcript turns Follow off: a wheel, a touch moving anywhere but on the player
card (a drag on the mini card moves neither the transcript under it nor Follow), a press on its scrollbar, a scrolling key with focus on a line or a button in the
transcript or, with focus nowhere, after a press in it, the arrow keys between lines, or closing
the section that is playing. Closing that section while paused leaves Follow on, so Play opens it
again; the owner ruled that intended (KNEG-455). Actual scrolls also release Follow unless they belong to the app's
reveal operation; this covers selection autoscroll, overlay scrollbars and focus reveal.
Opening Rename turns Follow off until it is explicitly enabled after the form closes. A search
hit turns it off while something plays. The chip is a toggle: pressed while Follow is on it
turns it off, and pressed while off it turns it on and centres the line the player is at,
wherever it is. Pressing a line or a word, Play selection or a summary reference turns Follow
on too, but centres a line only when the one playing is out of view. On Replay in a wide window,
the full player also carries the speaker/selection header and Follow chip while the transcript
column is visible.

The header's search button opens **Find** in place of the label: what is typed is marked in the
lines, case ignored and accents kept ("mote" does not find "möte"), with a count such as 2/5,
read out as "Match 2 of 5". Typing goes to the first match from the reader's place or, once Find
has gone to a match, from that one. Enter and Shift+Enter, or the up and down buttons beside the
field, move to the next and previous match, opening a closed section and centring its line. A
long transcript is shown a page at a time; Find looks through all of it and turns to the page
the match is on. Find never selects or plays a line; while something plays, moving to a match
turns Follow off. A playing line with matches shows them rather than its words until Find closes.
Escape or Close ends it and clears the query.
Ctrl+F or Cmd+F opens Find when the transcript is visible and focus is in the note workspace.
Editable fields and dialogs keep their shortcuts; inside Find, the shortcut selects its query.

In windows 1280px or wider a note's transcript is a column to the right of the note instead,
and the Transcript tab is hidden; crossing that width keeps playback, the reading position and
the selected lines, Find/query/current match, collapsed sections and an open speaker rename,
including its draft and focus. The transcript remains mounted as its layout changes. A note with no transcript has no column, and keeps the one-column layout at any width.
**Hide transcript**, beside Export and More above the editor, puts the note back in the
one-column layout with the Transcript tab, and **Show transcript** brings the column back; both
keep playback and the reading position the same way, and the choice holds for every note until
the app closes. Replay provides the full player and recording details without repeating the
transcript, at any width: in a wide window the player card sits at the foot of the transcript
column and moves into Replay while that tab is open, keeping its place and whether it was
playing. Audio continues across tabs through one player. Leaving the note stops playback.
Missing recordings offer the existing native WAV attachment flow. Summary references select the
supporting line and bring it into view — in Transcript, or in the column when the window is
that wide — and play its interval when audio exists. Tabs support arrow keys, Home and End; a
hidden Transcript tab is skipped. At widths of 900px or less, the list panel initially collapses
(and collapses when entering that width); the title bar's list toggle reopens it. Tabs wrap when
necessary.

A row that local Whisper timed word by word (KNEG-408) -- a media import, or a
meeting's whole-recording pass, on a Whisper engine -- is drawn word by word while
it plays, and the word being said is marked. Clicking a word selects its line and
plays from the word to the end, so a selection being played no longer stops at its
end (KNEG-448). Every other row is marked as a whole row, as before: notes saved before
word timings were kept, Parakeet, cloud providers and live captions, and a row whose
text no longer matches its words. With reduced motion asked for, the mark jumps
from word to word instead of fading. How far the mark sits from the sound on a real
Swedish recording has not been judged by ear yet (see Data compatibility for what
was measured).

Under the title, the meta row gives the note's date, the recording's length, its
people and where its transcript was made (KNEG-368): "Transcribed on this
computer", or "Transcribed by" the provider or server that made it. A meeting
whose saved transcript is the whole-recording pass was transcribed on this
computer; when its live captions came from a provider off this computer, the line
adds "· live captions by" that provider. A recovered meeting uses the same disclosure: its `.meeting.json` sidecar
keeps the actual live provider selected at Start. Older sidecars without that
field retain the local transcription attribution without guessing the live provider. A meeting saved from its live captions --
a finished local stream, the captions kept because the whole-recording pass
failed, or the note saved at Stop while that pass has not finished
([meeting recovery](KNEG_316_MEETING_RECOVERY.md#the-note-saved-at-stop)) --
names the live provider. Typed notes alone, notes saved before this was
recorded, and OpenWhispr and shared-folder imports say nothing.

A note's people (KNEG-362) are chips in its meta row, each with a button that removes
them, and **Add person** takes an email and, if wanted, a name. A person is their email:
a new one is trimmed and lower-cased, a second entry for one address is dropped, one that
isn't an address is refused in plain words under the row with the form still open, and a
new edits keep at most 200. An oversized imported list can shrink while it remains
over the cap, preserving unchanged imported entries; additions or renames above the cap are refused. An address an import already put on the note passes as it is, so
one that was never checked can't block changes to the note's people. Imported notes come
with theirs; nothing else fills them in yet (the calendar doing so is a follow-up). Saving
people isn't editing the note, so it doesn't move it up the library. The library's
**People** section, under the folders and the notes in no folder, lists 50 people at a time
with **Show more people** loading another bounded page. It counts everyone
named by email on a note and how many notes they're on, by the name on the newest note
that gives one; someone with a name and no email isn't listed. Pressing a person shows
**Notes with** them in place of the folders, with **Show all notes** to come back. They are
found among every note, not picked from the library's newest hundred, and listed as the
library is, at most a hundred and the most recently edited first; past that, a line says
how many of their notes are shown. Like the search, that is the panel's
state: a note opened from it keeps it, and back and forward don't return to it. A note's
people are part of what its summary was made from, and so are its speakers' names
(KNEG-605), so changing either marks a finished summary out of date and stops one being
made; a summary still waiting to start uses the people and names on the note when it
starts ([meeting summaries](MEETING_SUMMARIES.md)).

**Trash** (KNEG-401). **Move to Trash**, in a note's menu, does that without asking (the item
read "Delete" until 2026-12-05, KNEG-577), and so does dragging the note onto **Trash** at
the foot of the library:
"Moved “{title}” to Trash." shows above the note that opens in its place, the newest one,
with **Undo**. Nothing is deleted: the note keeps its transcript, its recording and the file
behind it, its people and its speaker names, and nothing empties Trash on its own -- it
holds a note until a person restores it or empties it. A note in Trash is in no list,
search, folder count, People count or shared folder, and the title bar's search and the
Meetings list leave it out too. **Trash**, at the foot of the library under People, says
how many notes it holds; pressed, its notes replace the tree, most recently deleted first,
each with when it went and how long its recording runs ("Deleted 3 Oct · 31 min"), and the
main area says what their recordings take on this computer ("Recordings in Trash take 412
MB on this computer."), with **Empty trash**. A note in Trash opens read-only, never in the
editor, so nothing saves into it: "This note is in Trash." with **Restore** and **Delete
forever**, its title and its typed notes as plain text. The same view shows when Back
returns to a note moved to Trash since. Restore brings it back as it was, in its folder --
or in none, when the folder was deleted meanwhile. Delete forever and Empty trash ask first,
naming the note and its recording's length, or how many notes and what their recordings
take, and say "Your original file isn't touched." when a recording was copied from an
imported file; no file name is shown. Empty trash deletes only the notes its question
counted: one moved to Trash while it was asking, through the local API say, stays. A
recording that can't be deleted -- an app holding the file open -- stops the whole
deletion with a line saying so, the notes still in Trash, and pressing again finishes.
After Move to Trash, focus goes to Undo; after Undo or Restore, to the note's title; after Empty
trash, or Delete forever inside Trash, to Trash's page; after Delete forever on a note
reached by Back, to the title of the note that opens in its place. Focus moves only while
nothing else has taken it since the button was pressed: put somewhere else while the action
finishes, or while the title waits for its editor, it stays there. The line above the note
that says these things is a live region, always there, so what comes into it is announced. Leaving Trash opens a note,
the newest when the one open was deleted forever. Discarding a meeting is unchanged: its recording is
deleted at once, not moved to Trash. The local API's `DELETE /v1/notes/{id}`, the CLI's
`notes delete` and the MCP `notes_delete` move a note to Trash too, and from then on treat
it as gone; only the app restores a note or deletes one forever.

Title, personal notes and summaries flush before tab changes, note changes and
native window closure. A failed save retains the draft and prevents those transitions;
retry remains available. Blank titles become “Untitled note”.

During a recording, **My notes** in the meeting panel is a separate editor from
the live **Transcript**. Notes are typed only there: **Take notes** beside Discard on
the Meetings page brings the meeting window forward on My notes with the keyboard in
the editor, or on the button that uncovers them when they are hidden for a screen
share, which it never presses itself (KNEG-369). The editor autosaves to memory and a `.notes.md` sidecar
beside the WAV. The panel's Stop action flushes its draft before ending the meeting.
Stop and Discard in Meetings ask the meeting window to flush and acknowledge the
draft first; a reported save failure keeps the recording open and shows an error.
If the panel cannot respond, Meetings offers **Stop recording anyway** and
**Discard anyway** so a broken window cannot leave capture running or force a save
of a meeting meant to be thrown away (KNEG-418). Neither asks the window again.
Both keep the notes the app already has and warn that the newest edit may be
missing; Discard anyway asks first, as Discard does.
Typed notes become the saved note body even if transcription fails. Discarding a
recording keeps nonempty typed notes as a notes-only meeting note. An interrupted
WAV and its notes sidecar can be recovered from Meetings (KNEG-316).

A meeting can be named, and given a folder in the Folder chip, before Start on
the Meetings page (KNEG-365). Rust keeps both with the session and in a
`.meeting.json` beside the WAV, so the saved note, a discarded meeting's
notes-only note and a recovered note all take them, however the meeting ends. A
meeting with no name is named for when it started. A folder deleted before the
note is saved is left out; after Stop or Recover the outcome says the note isn't
in a folder, while a discarded meeting's notes-only note, and the notes saved
when a recording can't be closed, are left out of it without a word. The
notification window's Record and the local API start an unnamed meeting in no
folder.

Settings › Meetings can delete each recording once its transcript is saved
(KNEG-409/422), off by default. The choice is captured at Start in the meeting's
plan; changing the switch affects the next meeting. A whole-file transcript or
settled local stream qualifies for deletion. A partial transcript keeps the
recording because it may be incomplete; a typed-only note keeps it because
nothing was transcribed. Those are separate outcomes.

A local `note_recording_state` marker is established only after the WAV is
attached to a live note. The marker refers to that exact attachment and records
its planned deletion or kept reason. It is separate from authored content,
recording details and shared-folder exports; older/imported notes have no marker,
and no text matching or backfill guesses their history. Replay explains an
intentional deletion and offers **Attach another recording** if another copy
exists. Kept wording describes this meeting's choice, regardless of the current
setting. A failed attachment leaves no kept claim on the first note; its recording
and plan remain eligible for Interrupted recovery.

A meeting saved with speaker labels switched on has them added afterwards, by a job on the
note. The job reads the recording, so a recording set to be deleted is deleted only once the job
succeeds or the person presses **Continue without speaker labels**; while the job is failed or
interrupted the recording stays, because it is the only way to retry. The note's automatic summary
waits for the job in the same way, since it names the speakers. See
[speaker labels after the save](KNEG_316_MEETING_RECOVERY.md#speaker-labels-after-the-save).

Deletion first establishes durable intent and performs a full WAL checkpoint,
then removes the attachment, sets the marker to deleted, removes the file and
commits within one writer transaction. A failed removal rolls back the attachment
change. A missing file with pending intent is read as **deleted-update-failed**:
the file is gone and attachment cleanup still needs an explicit **Retry deletion**.
The marker survives app restart. Retry checks the same key and live-note status
again inside the transaction, refuses notes in Trash, and is idempotent after
success. Replacing an attachment clears the old marker atomically. There is no
automatic deletion retry when opening a note or starting the app.

Filesystem removal cannot be rolled back. An app crash, force-quit, power loss,
or failed database commit after removal can leave an attachment referring to a
missing file. Reading the marker never repairs or deletes anything; it reports
the discrepancy and lets the person retry cleanup. Empty trash can likewise
leave notes in Trash with some recordings already removed when a later removal
fails, and its failure message now says so. Discard always deletes the recording.

## Data compatibility

- New meetings save the typed personal notes, or an empty body if none were typed.
  Media imports, including API imports, start with an empty personal-note body.
  Transcript, recording and automatic summary scheduling stay separate.
- Recording-source facts and transcription warnings are saved separately as
  `notes.recording_details`, returned as nullable `Note.recordingDetails`, and shown
  read-only in Transcript and Replay. Update requests cannot edit this field.
- Historical note bodies and OpenWhispr imports are preserved. A leading H1 matching
  the stored title is hidden as the old editor title representation, and removed
  from storage only on an explicit title/body edit. Opening a note does not write it.
  Other headings are retained. A historical body may mix transcript text, warnings
  and authored notes; no automatic migration attempts to guess which text belongs
  to whom. The stored transcript is still shown independently in Transcript.
- Migration `0006_note_workspace.sql` rebuilds FTS with a derived `transcript_text`
  column in the index itself, rather than duplicating that projection in `notes`.
  SQL triggers maintain it for all writers, including foreign imports and transcript
  updates. Structured segment text is indexed; legacy plain text is retained for
  search. Snippets prefer matching personal notes, then transcript text.
- Migration `0007_search_tokenizer.sql` rebuilds and refills both search indexes,
  notes and dictation history, with `unicode61 remove_diacritics 0` (KNEG-405). The
  default tokenizer folded å and ä to a and ö to o, so "for" found "för", "har" found
  "här" and "sa" found "så". Letter case still folds. Every accent now counts, so
  "cafe" no longer finds "café".
- Migration `0010_transcribed_by.sql` adds `notes.transcribed_by`, returned as
  nullable `Note.transcribedBy`: where the transcript was made, as JSON
  (`provider`, `name`, `onThisComputer`, and `liveName` for a meeting's
  live-caption provider), set by meeting saves, recovery and media imports.
  Existing notes keep NULL and show nothing; nothing guesses where they were
  transcribed. `notes_create` and the local API's create don't take it, and
  shared-folder packages don't carry it.
- A transcript segment may carry `words`, a list of `{text, start, end}` on the
  segment's clock (KNEG-408). Only local Whisper writes them, from the per-token
  times its server returns with every timed request, joined into words; no forced
  alignment is run. The pinned server was seen sending them on 2026-10-08
  (`crates/transcription-core/tests/word_timings.rs`, ignored, `ggml-tiny`, the
  English fixture): every row came back with words that spell it. Against the
  fixture's measured speech the first sentence's first word started 0.01 s late and
  the second's 0.37 s early, and each row's last word ran on to the row's end. A
  segment without words leaves the key out, so it is
  stored byte for byte as before, and one with a `words` in any other shape, which
  an imported transcript may carry, reads as none. Both search indexes read only
  `text`, so a word is found by its row, never by its timing. `Note.transcript`, which
  `notes_list` and the local API's notes return whole, grows by about 46 bytes a
  word: a synthetic hour of 9,000 words is 169 KB without them and 589 KB with
  (`an_hour_of_words_is_measured` in `transcript.rs`). Media import's own answer to
  the screen (`MediaImportResult.segments`) carries no words.
- Migration `0011_note_trash.sql` adds `notes.trashed_at`, returned as nullable
  `Note.trashedAt`: when the note was moved to Trash, as `CURRENT_TIMESTAMP` writes it, and
  NULL for every note the migration finds. Not `deleted_at`, which is OpenWhispr's sync
  tombstone, refused by the schema checks and filtered out by the importer. A partial index
  holds only the notes in Trash. Every query that lists, searches or counts notes asks for
  `trashed_at IS NULL`. Its title, notes, folder, people and speaker names are refused for
  one in Trash ("This note is in Trash. Restore it to edit it."), as are attaching a
  recording and asking for a summary, and the local API answers `404` for one; `notes_get`
  alone still returns it. Its search index rows are kept, so Restore needs no re-indexing.
  `recordings::storage_keys` is deliberately not filtered: a note in Trash still owns its
  WAV, so crash recovery never offers it as an interrupted meeting. Moving a note to Trash
  cancels a summary queued or being made for it, and its summary can't be edited. Delete
  forever and Empty trash follow `delete_attached`'s order (`recordings::empty_trash` says
  why): a full WAL checkpoint first, so the move to Trash is on disk, and nothing deleted if
  it can't finish; then, in one transaction, the rows of the notes still in Trash deleted and
  their files removed, a file already gone counting as removed and any other failure rolling
  the deletion back with a plain-words error; then the commit. A file is never removed after
  the commit, where a crash would leave a WAV no note owns for recovery to offer back; the
  worst left is notes still in Trash without their recordings -- after an error the person
  saw (a later file that wouldn't go, a failed commit), or after an app crash or force-quit between removal and commit, or a power loss before the
  commit reached the disk, with no error at all -- and pressing again finishes. The OpenWhispr
  importer still needs an empty `notes` table, and notes in Trash count; its refusal says
  how many are there.
- `notes.participants` keeps its shape, a JSON array of `{displayName, email}` read
  leniently, and needed no migration (KNEG-362). `notes_set_participants` writes it
  whole, and keeps what it didn't make: an entry sent back as the screen read it is
  written back as stored, with every key and value an import put on it (its keys in
  alphabetical order); an address already on the note passes unchecked; and entries the
  screen can't show -- not objects, or with no text email or name -- stay, after the
  people. Only new entries are written as `{displayName?, email?}`. What is lost: the
  order of keys within a kept entry, the place of those unshown entries in the list, and
  a value that isn't a JSON array at all (malformed JSON, an object, a string), which
  shows as no people and is replaced by the first edit. An entry the person removes goes
  whole. Emails and names are trimmed of what Rust's `str::trim` strips, in SQL and on
  the screen alike. `people_list` and `notes_list`'s `person` (an email) read it; the
  local API, CLI and MCP return it as before and have no people filter.
- No user-editable transcript API was added. Existing note exports and separate summary
  exports retain their behavior.

## Verification

Automated coverage includes storage migration backfill, body preservation, transcript
search with empty personal notes, index update/deletion, note wire shape, empty import
bodies, literal transcript copying and generated types. Frontend build/tests, affected
Rust tests, strict Clippy and repository settings/command/capability audits passed.
Counts: desktop Rust 388 passed / 4 ignored, notes 71, storage 66, local API 50,
and frontend 27 passed. Native checks below are separate evidence.

Native Windows WebView2 validation used a disposable profile and synthetic notes/audio:

- Matching legacy title handling without writes on opening; explicit title/body save.
- Literal transcript copy and three-tab navigation; blank titles and keyboard focus.
- One audio instance continuing across tabs with compact controls.
- Forced SQLite save failures blocking navigation; retry retaining drafts.
- Forced failure on native close keeping the window open, followed by immediate
  close persisting title and body edits (checked in SQLite).
- Missing-recording/transcript states and a 720px viewport with every tab visible.
- Existing synthetic-provider summary smoke: generation, edited-result retention,
  cancellation and source navigation into Transcript.

Reproduce only against a disposable native profile:

```powershell
$env:KW_AUTOMATION_PROFILE = Join-Path (Get-Location) 'target/notes-smoke/profile'
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path (Get-Location) 'target/notes-smoke/webview-native'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9337'
# Start Vite on 5183, then the debug desktop binary with these variables.
# Optional summary regression, before closing the window:
node tools/visual-check/summary-smoke.mjs --isolated-profile
node tools/visual-check/notes-smoke.mjs --isolated-profile --close-window
```

The Notes smoke creates synthetic notes/audio and a temporary failure trigger only
in `target/notes-smoke/profile`. Reports and screenshots are under `target/notes-smoke`.
The summary smoke changes provider settings and uses a loopback synthetic provider.
Never point either smoke at the normal app profile.

On 2026-09-28, a second disposable native WebView2 profile checked the
main-to-meeting save request and acknowledgement, rejection on a synthetic save
failure, and a synthetic saved note with separate authored content, transcript and
player-only Replay view. The report and screenshot are under
`target/kneg300-native2/`. The app and dev server were stopped afterward. This
did not record a real meeting or exercise the editor's Stop/Discard sequence with
live audio; those KNEG-300 acceptance checks remain for a real meeting session.
The current frontend passed typecheck, build, 56 tests and the capability audit;
12 meeting composition/lifecycle tests and three notes-sidecar tests passed in
Rust. `git diff --check` passed.

The transcript column of KNEG-448 (2026-10-12) was measured in headless Edge against the dev
fixtures, not in the Tauri window: `tools/visual-check/transcript-column.mjs`, seventeen claims
in both schemes at 1440x900 and 1000x720 (the README's Transcript column section), with the
sections, turns, selection, Find and Follow decisions unit-tested in `transcriptLayout`,
`transcriptFind`, `followScroll` and `playerControls`. Its claim 15 played a meeting of 1,500
lines, Follow scrolling the column to the playing line, with no long task. The two smokes above need the native app: `notes-smoke` presses the
player's Play by its new class (`.recording-play`), and `summary-smoke` finds the line a
source selected by `.transcript-row-current`, which the selected line keeps, in the note's
transcript in either layout.

Both ran on 2026-10-23 in a disposable native profile, a debug build of `main`'s tree at
`db3c1c1`, with WebView2 on CDP 9337 and synthetic data:

- `summary-smoke` passed. A first attempt that day failed on an evaluation error whose text was
  lost, and was not reproduced.
- `notes-smoke` failed at its first tab switch, three runs of three: right after Replay → Notes,
  `audio.paused` was true. Each slot rendered the player under its own parent, so a move
  between slots mounted a new `RecordingPlayer`, and with it a new `<audio>` that loaded from
  nothing (`readyState` 0, `currentTime` 0) before resuming the old one's position. A narrow
  window has had two slots since `96a0a01` (KNEG-455), so this hit every Replay ↔ Notes switch
  there. A scratch copy of the smoke that waited for the resume passed all eight groups.

That was KNEG-488. The fix renders the player once, into an element that the slot on screen
holds (`NoteWorkspace.tsx`, `holdPlayer`), so a tab switch, a crossing of the width or hiding
the column moves the same `<audio>` and playback never stops. Measured afterwards:

- The repository's `notes-smoke`, as written, passed all eight groups, three runs of three.
- Over CDP, the element stayed playing through Replay → Notes → Replay (`currentTime` 0.272,
  0.28, 0.884, 1.202) with one `play` event in all.
- In headless Edge, `note-playback.mjs`, which now requires the same element after every move
  and has a check for the narrow Replay ↔ Notes switch, passed all five checks.

The other real-window checks of the column stay on KNEG-378.

Native file-dialog attachment/cancellation was not exercised in this pass. macOS,
Linux, hosted CI and release validation remain unverified. Synthetic audio/provider
checks do not establish real-meeting transcription or summary quality; KNEG-278's
model-quality limitations still apply. Remaining checks are tracked on KNEG-297.


## Lightweight desktop library (KNEG-420)

Desktop Notes and recent Meetings read `notes_list_summaries`: title, dates,
folder, type, people, duration, Trash state and a stored-transcript flag. Bodies,
summaries and transcript/word JSON are read through `notes_get` only for the
selected note. Existing `notes_list`, HTTP and MCP full-note contracts remain
unchanged. Lightweight lists break equal update-time ties by descending id.

Title/body autosave acknowledges the committed write through `notes_get_summary`
and updates the library entry without rereading folders or scanning Trash files.
A note with email participants also refreshes People because updating it may
change the newest display name chosen for an email. Person-filter entries are
patched from the same metadata, with delayed reads guarded against older results.
Structural changes and participant edits still refresh authoritative backend data.
A metadata-refresh failure is reported separately from a failed save.

**Past the newest hundred (KNEG-601).** The library reads the 100 most recently
edited notes. Its folder counts and the notes in no folder used to come from those
alone, so a folder whose notes were all older read 0 and "No notes in this folder."
Now:

* The counts come from `notes_counts`: in all, in no folder, and per folder, outside
  Trash.
* An open folder that holds more notes than were loaded reads its own, up to the list
  command's 500. So do the notes in no folder, through `notes_list_summaries` with
  `unfiled`.
* A closed folder shows its count until it is opened.
* Past 500, a line under the group says how many of how many are shown, and that
  search finds the rest.
* These reads are kept for one library revision. A reload reads them again. A save
  updates them as it updates the newest hundred.
* Each group's read stands alone. One that fails says so, with **Retry**, and the
  others still list their notes.
* The page's list, which dragging and opening use too, is the newest hundred
  together with what the groups read.

`tools/visual-check/notes-library-counts.mjs` cuts the library's own read to its
newest note against the fixtures. Before this change, all three of its checks fail;
after it, they pass.

Search projects timestamps from SQLite without returning transcript text or word
arrays, validates playable segment field shapes, and computes the selected start
on the same clock as Transcript rows. It still uses the existing FTS ranking and
read transaction. No migration or new index is required.

## A note changed elsewhere while it is open (KNEG-598)

The local API's `PATCH /v1/notes/{id}` and the app's autosave both replace a note's
title and text. Until 2026-12-11, any keystroke after an API edit saved the app's
older copy over it, and nobody was told.

**The app's save is now guarded.** It sends the title and text it last read or
saved, and `notes_update` writes only if the note still holds them
(`notes::update_if_unchanged`). If the note doesn't, nothing is written and the note
says it was changed outside this window. It offers two choices:

* **Reload note** saves any separate summary draft, reads the stored version again
  and drops the conflicted title and body.
* **Keep my version** saves what was typed over the other change.

Typing in the title, body or summary while reloading or switching notes cancels
the switch. The draft stays open, including any failed save, until the writer
tries again. A failed summary save also leaves the editor open.

A title save is checked against the title only, so an API edit to the text doesn't
hold up a rename.

**Not changed:**

* The local API's own write is unconditional, as before. No API client holds a draft
  to guard.
* Nothing tells an open note when the API writes. The app finds out at its next save.
* A move to a folder, through either path, is never checked. Autosave never sends one.

`tools/visual-check/note-changed-elsewhere.mjs` covers the conflict and both choices.
On the code before this change, its first check fails: the typed title replaced the
API's.

## External Trash changes (KNEG-424)

The selected note checks its metadata every two seconds while the window is
visible, and on focus. It does not reload the editor, full bodies or library.
If the note is moved to Trash or permanently deleted elsewhere, its mounted
draft stays here and editing stops. **Copy draft** includes typed notes and the
current summary draft. Restore keeps editing paused until **Save retained draft**
is chosen. **Discard unsaved draft** permits navigation without silently replacing
retained text. Read failures are not treated as proof that the note was deleted.
Trash duration falls back to the saved meeting duration when audio was removed.

## Unsaved edits and page switches (KNEG-587)

A note edit that has not been saved does not leave with the page. Switching page
saves an edit still waiting on autosave and goes, with nothing asked. If a save
has failed, the switch opens **Unsaved changes**, the dialog Settings drafts use.
**Save changes** tries again and leaves only if that works. **Discard changes**
drops the edit without writing it. **Stay** keeps it on screen with its error. A
failed edit is never retried by itself on the way out, nor when the title field
loses focus. The summary draft is covered by the same entry.
`tools/visual-check/note-draft-navigation.mjs` covers the page switch; on the
code before this change it fails at the first failed save.

Notes typed in the meeting window use the same autosave, and page switches don't
unmount that window. What a failed save costs there (KNEG-592), read from the code:

* **The edit stays on screen**, with the failure and **Retry save**.
* **Where it failed decides what the note gets.** Rust stores the text in memory
  before it writes the copy that survives a crash (`NotesDraft::update`). So a failed
  disk write still puts the latest text in the note that Stop saves; only the crash
  copy is behind. A save that never reached Rust leaves the edit only in the window.
* **The window's own Stop** saves first. If that fails, the meeting goes on recording
  and the window offers **Stop recording anyway**, as the Meetings page does
  (KNEG-418). The window says the most recent edit may be missing.
* **When the meeting ends**, the window tries the save once more and then drops the
  edit, as before KNEG-587. Rust refuses that save, because the meeting's draft is
  already closed, so it changes nothing. That includes a meeting ended with Stop
  recording anyway.
* **The window can't be closed while a meeting runs.** It has no close button, and
  Alt+F4 is refused (`meeting::indicator::on_window_event`), so its edits aren't lost
  that way. The native window test sends the window what Windows sends for Alt+F4, once
  while recording and once after the meeting, and only the second closes it (KNEG-641).

`tools/visual-check/meeting-window-save.mjs` covers the window's Stop. Stop pressed
on the Meetings page asks the window over an event, which the fixtures can't carry
between pages. That path is the Meetings page's own.

Quit from the tray asks the same way (KNEG-597). Until 2026-12-09, with no
meeting running it exited at once, and an edit whose save had failed was lost.
The main window acknowledges Quit before waiting for pending saves, even when
hidden. A successful save allows Quit. A failed save brings the window forward
with **Unsaved changes**. **Save changes** and **Discard changes** quit,
while **Stay** keeps the application open. The question has no deadline.

Only a window that never acknowledges the request uses the five-second exit
fallback. Once acknowledged, a stalled save pauses Quit after 15 seconds
and lets the write continue. This also covers a stalled write after choosing
**Save changes** or **Discard changes**. If contact with the window is lost during the initial
wait, the native side stays open after 30 seconds. In either case **Save not
confirmed** offers **Stay** to review or copy the draft, **Try again**
to start a new Quit request, or **Quit without saving** to accept losing
unconfirmed edits. A retry that gets no answer returns to the same question.
Each way out of Quit's meeting questions
checks for drafts, including **Quit now**.
