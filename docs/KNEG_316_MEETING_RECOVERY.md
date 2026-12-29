# Interrupted meeting recovery (KNEG-316)

An interrupted meeting can leave a WAV in the application's `meetings` directory
without a `note_recordings` row. Personal notes may also be in the matching
`.notes.md` sidecar, and the name and folder chosen before Start are in the
matching `.meeting.json` (KNEG-365), written as the meeting starts, with
whether the recording is deleted once its transcript is saved (KNEG-409). The
**Interrupted** section of the Meetings page's list panel lists these files
while no meeting is running, by that name when it has one, and offers recovery
one recording at a time. Nothing is transcribed or saved until the user presses
**Recover** on a row.

A note in Trash (KNEG-401) still owns its WAV -- Restore brings the recording back
with it -- so that WAV is attached, not interrupted, and is never offered here. It is
removed only when the note is deleted forever or Trash is emptied, and only inside the
transaction that deletes the note's rows, before it commits
(`recordings::empty_trash`, the order `delete_attached` uses): a file that can't be
removed rolls the deletion back, so no WAV is ever left that no note owns, to come back
here as an interrupted meeting.

Recovery checks that the WAV is still a regular, unattached file in the owned
directory. A WAV left open by `WavWriter` has zero lengths in its header; the
recovery action validates its exact 16 kHz mono PCM format and fills in those
lengths without changing sample bytes. It also accepts a WAV whose header was
finished before the app stopped. A different or damaged format is refused, with
its file and notes sidecar left in place.

A recording whose meeting was stopped already has a note, saved at Stop, and
recovering it completes that note: see [the note saved at Stop](#the-note-saved-at-stop).
The rest of this section is a recording with no note.

The existing whole-file local engine transcribes the WAV. Optional speaker
labels follow the normal meeting setting and are added after the note is saved,
as for Stop ([below](#speaker-labels-after-the-save)). The note's body comes only from the
typed sidecar. A failed transcription still saves nonempty typed notes, with a
recording detail that names the failure. The note takes the meeting's name, or
is named for when the recording started (read from its file name), and is
saved in the chosen folder; a folder deleted since is left out, and the outcome
says so. An unreadable `.meeting.json` is ignored, with a warning in the log.
The note and WAV attachment commit in one transaction, so a failed save leaves
neither a duplicate note nor an attachment claim. Both sidecars are removed
only after that commit. Then, if the `.meeting.json` says to delete the
recording -- or, with no `.meeting.json`, the setting says so now -- and
segments were transcribed, the attachment and the WAV are removed together,
once any speaker labels queued for the note have settled
(`recordings::delete_attached`), once a full WAL checkpoint has put the note on
disk; a recovery of typed notes alone keeps the WAV, and its recording details
end by saying it was kept because nothing was transcribed from it. A deletion
that fails is said there too ([notes workspace](NOTES_WORKSPACE.md)).
A `.meeting.json` written before KNEG-409 has no delete choice and keeps it. If
there are neither typed notes nor transcribed segments, recovery leaves the WAV
available for a later attempt. Recovered notes say that audio may end abruptly
and that the original capture-source measurements are unavailable.

A meeting that ends without a note owning its WAV -- the recording could not
be closed, nothing was transcribed and nothing typed, or the note was saved but
the WAV could not be attached to it -- keeps its `.meeting.json`, so the note
recovered from that WAV is still named, filed and kept or deleted as the
meeting chose. A discarded meeting's WAV is deleted by the recorder, so its
`.meeting.json` goes too, even when the typed notes beside it could not be
saved and stay on disk.

New recording names include a UUID, and `WavWriter::create` refuses an existing
path, so starting another meeting cannot overwrite an orphan from a prior run.

## A meeting that was cut short

Most recordings with no note are left on purpose: a quiet room keeps its
recording. A meeting the application never saw end -- it crashed or was closed
while the meeting ran or was being saved -- is told apart by an empty
`.unfinished` file beside the WAV, written at Start and removed when the meeting
ends in any way the application sees: saved, nothing transcribed, failed or
discarded. A recording made before the marker existed has none.

For a recording that still has the marker, the window says so on every screen
but Meetings -- "A meeting was cut short before it was saved. Its recording and
typed notes are kept on this computer." -- with **Recover in Meetings**. On
Meetings, recordings with no note come first under Recent, ahead of saved
meetings, as one row: "3 unfinished recordings", with **Review**. The list
waits behind it however few there are (until 2026-12-05 up to three were
listed straight away, a choice made while building that the owner then
reversed). Each reads "Not a note yet · recording kept" and has **Recover** and
**Delete**. A meeting cut short while it was being saved
usually has its note already, and both the sentence and the row say that instead
([the note saved at Stop](#the-note-saved-at-stop)). Until 2026-11-17 they came after up to twenty
saved meetings, read "Not transcribed", and the page could say "No meetings saved
yet." above them; read from Notes, the meeting looked deleted. From then until
2026-11-24 each was a card of its own ahead of every saved meeting (KNEG-575).

**Delete** (2026-11-24, KNEG-575) removes the notes typed during the meeting,
then its name and folder kept in the plan, then the recording, after a question
that says so. A failure stops the delete, is shown as an error, and leaves the
recording listed so Delete can be pressed again. If the notes went before a
later failure, the recording stays listed without them; the error says what went.
The empty running-meeting marker is removed last, with failures only logged.
Until 2026-11-25 the recording was removed first and a failure to remove the
notes was only logged, leaving notes on disk that nothing listed. **Delete all**
asks once for all of them and stops at the first that fails. It is refused while
a meeting is being recorded, saved or recovered, and for any recording a note
owns, a note in Trash included. Until it existed a recording could only be
recovered, and one with nothing in it could not be: Recover refuses a recording
that transcribes to nothing and has no typed notes, so it was listed for ever.

Automated, on Windows: unit tests check that delete removes the four files and
leaves a second recording alone; a recording a note owns is refused and left in
place; a name outside the folder, a file that is not a WAV and a missing one are refused; a
second delete says the recording is gone; notes that cannot be removed leave the
plan and recording listed and deletion succeeds after the obstruction is removed;
a plan that cannot be removed leaves the recording listed without its typed notes
(`meeting::recovery`, six delete tests). Two more unit tests in `meeting::draft`
check fallible notes and plan removal: an existing file is removed, an absent file
is accepted, and a directory is an error. These unit tests do not exercise the
application.

Quit from the tray no longer cuts a meeting short without asking. While a
meeting is being recorded it offers **Stop and save, then quit** or **Keep
recording**. While one is being saved it offers **Quit when saved**, **Quit
now** or **Cancel**; only **Quit now** leaves the meeting in the state this
section describes. An exit that does not come through that question, while a
meeting is being recorded, closes the recording and keeps it, with what was
typed, for recovery. Until 2026-11-20 it deleted the recording.

**Stop and save, then quit** first asks the meeting window for any typed
notes it has not sent yet, as the window's own Stop does. If the window does
not answer, or says a save failed, the meeting is not stopped and the
application stays open and says so. It also stays open, and says so, if the
meeting ends without a note.

Starting KnegisWhisper a second time shows the copy that is already running.
Before 2026-11-20 a second copy started beside the first, listed the first
one's live recording here as interrupted, and stopped its model servers.

## Speaker labels after the save

Until 2026-11-17 Stop and Recover analysed speakers before saving the note.
That step takes about five minutes per hour of recording, and nothing about the
meeting was in the database until it finished, so a process that ended during
it left no note. A report of exactly that, from somebody else's Windows computer
on v0.2.0, is what changed it (KNEG-562). The cause of that crash is not known: the
diarizer is a separate process whose failure the code already survived, so the
application itself ended, and a release build then wrote no log.

Now the note is saved first, with its transcript unlabelled, and
`note_speaker_jobs` (migration 0015) holds a job that adds the labels:

- **Queued with the note**, in the same transaction, when speaker labels are on
  and the saved transcript is a whole one with timings and no speakers of its
  provider's own. The running transcript kept when the whole-recording pass
  fails is not labelled, as before.
- **Run one at a time by a background worker**, which starts the diarizer with
  no console window, a deadline of ten minutes plus the recording's length, and
  bounded output, and ends it if the job is dismissed or the note goes to Trash.
- **Applied only to the transcript they were worked out from.** A note whose
  transcript changed meanwhile is left alone and the job fails saying so.
  Wait for a queued or running job to finish before moving a line (KNEG-578).
- **Manual corrections survive speaker analysis.** The line keeps its corrected
  speaker. Restore uses the latest detection, with any previously typed name
  taking priority.
- **Never restarted on its own.** A job that was running when the application
  ended is marked interrupted at the next launch. If analysing that recording
  is what ended the application, starting it again would end it again.
- **The note says what happened**, over its transcript: still being added,
  failed or interrupted with the reason under Details, with **Retry speaker
  labels** and **Continue without speaker labels**. A note that continued
  without them offers **Add speaker labels** while its recording is attached.
- **The summary and the recording's deletion wait for the job.** The automatic
  summary names speakers, so it is queued when the job succeeds, fails, is
  interrupted or is dismissed. A recording set to be deleted is deleted when the
  job succeeds or is dismissed, and kept while it is failed or interrupted. A
  deletion that could not be handed over stays asked for and is tried again.
- **Trash stops the job, and Restore brings the summary.** A note moved to Trash
  has its job dismissed with no summary queued, since nothing works on a note in
  Trash, and the deletion its meeting asked for is dropped: the recording goes
  when Trash is emptied. Restored, the note gets its automatic summary when
  summaries are on, and offers **Add speaker labels**. If the summary cannot be
  queued the note is restored all the same.

Until 2026-12-01 the application ending before the whole-recording pass
finished still left no note: a crash, the process being ended, or **Quit now**.
The note is now saved before that pass too ([below](#the-note-saved-at-stop)).

The application's log is now also written to `logs\knegiswhisper.log` in its
data directory, with any panic, so the next such report has something to read
([security](SECURITY.md#logging)).

## The note saved at Stop

Until 2026-12-01 nothing about a meeting was in the database until its
whole-recording pass had finished. That pass takes minutes on a long recording,
so a process that ended during it left a recording to recover and no note. This
is the half of KNEG-562 that moving the speaker labels did not reach.

Stop now saves the note first, whenever the pass is going to run and there is
anything to save:

- **What it holds.** What was typed, and the running transcript from during the
  meeting, with where that transcript was made: captions from a provider off
  this computer say so (KNEG-368). Its recording details say that the whole
  recording had not been transcribed when it was saved, and that Recover
  finishes it if the application closed first.
- **What it does not get yet.** No automatic summary and no speaker labels. Both
  are queued when the note is completed. The recording is not attached either: a
  row in `meeting_provisional_notes` (migration 0020) says which note the
  recording belongs to. So everything this document says about a recording
  with no owner still applies to it. It is listed, it is raised at the next
  launch when the meeting was cut short, and it can be recovered or deleted.
- **Completed in place.** When the pass finishes, the same note gets its
  transcript, recording details, where it was transcribed and its length. Its
  body, title and folder are not written, so an edit made while the pass ran is
  kept. The recording is attached in the same transaction, so the claim goes
  only with the attachment (KNEG-599). Until 2026-12-09 it was attached in a
  second write: a failed attachment, or the application ending between the
  two, left a completed note that nothing linked to its recording, and Recover
  made a second note. When the transaction fails, nothing is written, the
  meeting ends as failed, and Recover completes the same note. Then the
  sidecars are removed, as before. A pass that fails completes the note with
  the running transcript and says so; a pass that hears nothing completes it
  with what was typed.
- **Nothing in it.** If the pass hears nothing and nothing was typed, the note
  is deleted and the meeting ends as nothing transcribed, as before. If somebody
  wrote in the note meanwhile it is kept, and its recording stays listed.
- **Moved to Trash or deleted while the pass ran.** A new note is created when
  the pass finishes, as Stop always did.
- **If the application closed first.** The window says "A meeting was cut short
  before its whole recording was transcribed. Its note holds what was saved when
  it stopped, and its recording is kept on this computer." The row on Meetings
  reads "Saved as a note · recording not added to it yet". **Recover**
  transcribes the recording and completes that note, attaching the recording in
  the same transaction; what was typed is not written again, because the note
  already holds it and may have been edited. A recovery that transcribes nothing
  changes nothing and says so. **Delete** removes the recording and leaves the
  note, whose details then say the recording was deleted before the meeting had
  finished saving, and queues the note's summary.
- **Not saved first.** A clean local-streaming session runs no pass and is saved
  as before. A meeting with nothing typed and no running transcript has nothing
  to save first, so if the application closes during its pass it is recovered
  as a new note, as above. A first save that fails is logged and Stop carries
  on as it did before. Such a meeting's note is saved with its recording in one
  transaction too (KNEG-599). When that fails, the note is saved with a claim on
  its recording, and Recover completes the same note (KNEG-625). It gets no
  summary and no speaker labels until then, and its recording details say so.
  When the claim fails as well, the note is saved alone, because losing it would
  be worse. Its recording is offered under Interrupted, where Recover makes a
  second note. That is the one way left to get two, and it needs two database
  errors in a row.

The alternative was a job on the note with its own worker, as speaker labels
have. It was not built: the pass would then run beside a new meeting on the one
local model server, and the note would need new states with their own Retry.
Keeping the pass inside Stop keeps the next meeting waiting for it, as now, and
the existing Recover is the retry.

## Validation

Local automated checks cover LF migration bytes (KNEG-323), streamed WAV header
repair and refusal of foreign audio, no overwrite of an interrupted WAV,
unattached-file discovery, atomic note/attachment rollback on duplicate keys,
and lifecycle reservation during recovery. A disposable native launch was
attempted on 2026-09-28 with a synthetic unfinished WAV and sidecar, both by
launching the debug binary and through `tauri:dev`. The process opened a window
but stalled before `Db::open`; the isolated database was never created and
WebView2 did not expose its debug port. The processes and Vite server were
stopped.

The recovery path has since crossed real WebView IPC twice, both times in a
hidden native WebView with an in-memory database, a disposable profile and
synthetic transcription output, not a real crash or model:

- `meeting::native_recovery_test::recovered_provider_and_lightweight_notes_cross_native_ipc`
  recovered a meeting and checked its provenance, listing and update metadata
  ([KNEG-423/420 validation](KNEG_423_420_VALIDATION.md)).
- `native_meeting_progress_and_settings_ipc` ran a real recovery that reported
  Preparing recording, Transcribing recording and Saving note
  ([three-issues validation](KNEG_THREE_ISSUES_VALIDATION.md)).

Neither presses the Meetings page's Recover button, and no recording interrupted
by a real crash has been recovered. That by-hand step is item 34 of KNEG-378:
end the app's process mid-meeting, then press Recover under Interrupted.

### Quit and a second copy (2026-11-20)

Automated, on Windows: what Quit does for each meeting state, which button is
which answer and that a closed box stays, one question at a time, a wait that
ends when the meeting is saved, one cancelled before and one cancelled during a
look, the exit taken once, a meeting counted as ended without a note, and a
notes reply read for its own request only (`quit`, twelve tests); which copy
has the plugin's guard, and the data folder's lock refusing a second claim and
not a second folder (`single_instance`, four tests).

Not done, and needing a person at the tray. Each wants a throwaway profile
except the last:

1. Quit while recording. **Keep recording** changes nothing. **Stop and save,
   then quit** exits by itself, and the note is there at the next launch with
   the words typed just before Quit. With nothing said, so that nothing is
   transcribed, it stays open and says the meeting has no note.
2. Quit while a meeting is being saved. **Quit when saved** changes the tray's
   Quit line and exits by itself with the note saved. **Quit now** leaves the
   recording raised as cut short at the next launch, with the note saved at
   Stop when anything was typed or heard, and Recover puts the whole transcript
   into that note.
3. Quit with no meeting exits at once.
4. End the application some other way while recording, for example by signing
   out of Windows. The recording is offered for recovery and plays.
5. With no profile set, start the application a second time. No second process
   stays, and the first window comes forward from the tray. With
   `KW_AUTOMATION_PROFILE` set, a second copy still starts.

Run on 2026-12-01, for the data folder's lock only: a second copy of the debug
build was started with `KW_AUTOMATION_PROFILE` set to the data folder of a copy
already running. It logged "another copy of KnegisWhisper is using this data
folder; this one is exiting" and ended within a second, and the first copy kept
running. That is the lock, in the application. The plugin's half of step 5, with
no profile set, was not run: a development build with no profile opens the real
data folder.

### The note saved at Stop (2026-12-01)

Automated, on Windows: the claim's rules over a real SQLite database
(`kw_notes_core::provisional`, eleven tests: saved with its claim and no jobs, a
second claim refused, Trash and Restore, completion writing only the pass's
fields, a queued summary re-read, speakers queued with the attachment, a failed
attachment rolled back, a note gone or in Trash left alone, release, discard);
the note Stop saves first, its completion with an edited body kept, a note
moved to Trash meanwhile, a pass that heard nothing, a typed-only and a failed
pass, recovery completing the claimed note and recovery that fails changing
nothing, and Delete leaving the note (`meeting::tests`, twelve tests); the
window's sentences (`tests/interruptedNotice.test.ts`).

Not done: any of it in the application. No meeting has been stopped on this
build, no process has been ended during the pass, and Recover has not been
pressed on what that leaves. `keep`, the function that joins the tested pieces,
is reachable only from a running meeting and has no test of its own.

### Speaker labels after the save (2026-11-17)

Automated, on Windows: the job's rules over a real SQLite database
(`kw_notes_core::speaker_labels`, fifteen tests: queue, claim, finish, fail,
retry, dismiss, launch recovery, Trash and Restore, deferred deletion, a waiting
summary's dropped progress); a stopped and a recovered
meeting saved with a queued job, an attached recording, no summary job and no
deletion, with no diarizer run (`meeting::tests`); the labels attached to a
saved transcript (`speaker_labels::tests`); the running-meeting marker
(`meeting::recovery::tests`).

Run once by hand: `the_installed_diarizer_labels_a_real_recording`, ignored by
default, started the installed sherpa diarizer the way the job does over the
6.3-second speech fixture and attached its one turn to a transcript. That
verifies the process launch and the labelling, and nothing further.

Seen in headless Edge against dev fixtures, not in the Tauri window: the note's
status line in each state, light and dark, at 1400 and 900 px; the window's
notice on Notes; the interrupted row first under Recent.

Not done: a real meeting stopped in the application with speaker labels on; the
application's process ended while the job runs, and while the whole-recording
pass runs; the log file and panic record in a release build. The reporter's
computer has not been examined, so whether their recording is still in the
`meetings` folder is unknown.
