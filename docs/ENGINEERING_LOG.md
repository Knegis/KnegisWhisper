# Engineering log — judgement calls, deviations, and carry-forward

A record of choices made in the moment and why: what was decided, what the alternative was, and
why the alternative was rejected. The reasoning is the point, not the outcome.

This file is **committed**, unlike the scratch `DECISIONS.local.md` it grew out of. The reason is
in the first entry below: several of the findings here are latent defects that were invisible by
inspection, and a record of them that lives only on one machine is not a record.

Newest entries first. The carry-forward section immediately below is the exception — it is
maintained in place rather than appended to, because its purpose is to be current.

---

## 2026-12-31 — Parakeet is loaded before the recording ends, and Whisper files are hashed once (KNEG-791, KNEG-767)

**Parakeet.** Each dictation started `sherpa-onnx-offline`, which spent about 2 of its 3 seconds
loading the model. The obvious cures were a server or the C library. The websocket server in the
archive is believed to listen on every network interface, as the streaming one did in KNEG-484, and
the C library is not in an installed engine's folder, so either would have cost a new exposure or a
new download. The program has a property that makes both unnecessary: it loads the model before it
opens the audio path. On Windows that path can be a named pipe, so the application starts the
program when recording begins and hands over the audio when it ends.

The program opens the path twice, once to ask whether it exists. The first attempt answered one
opening and hung, which is why the feed has several pipe instances. The pipe's name is random, and
the caller's process id is checked before anything is written, because a pipe's default permissions
let other accounts open it for reading. In a check with the real model, another process opened the
pipe first and read 0 bytes. Every failure ends in a fresh run, except the time limit, which would
only be waited out twice.

The plan said standard input would do the same on Linux and macOS, from reading `wave-reader.cc`.
Running the Linux program showed otherwise: `FileExists` in another file accepts only a regular
file. Those systems keep today's behaviour.

The cost is about 720 MB for five minutes after a dictation, and a model load right after each
answer, which took 3.2 s of processor time. Nobody has measured what that does to a local cleanup
model running at the same moment.

**Whisper.** `is_installed` hashed every installed model on each status read, at the start of a
meeting and before a re-transcription. It now trusts a record of digest, size and modification time
beside the model, written only after a full pass. Install still hashes. As with the GGUF record,
this finds damage and not a deliberate swap that keeps size and date. The folder belongs to the
user's own account, and whoever can write there can already replace more than a model.

**Not checked:** either change by hand in the built application.

## 2026-12-31 — A meeting records the output for calls too (KNEG-752)

Windows has a default output for everything, and can have another one for calls. A meeting recorded
only the first. A call app that follows the second left the others out of the recording, and nothing
on screen said so.

`Outputs` already holds several captures, so it now follows both defaults in the same way. The
vendored cpal asks for `eCommunications` as well, which upstream has no call for.

- *It is opened after the first drain, not at Start.* Start already waits for one driver, and a
  second slow one would hold up the microphone too. The price is about a second.
- *If it can't be opened, the log says so and the screen doesn't.* The call is often on the ordinary
  output, which is recorded, and then the warning would be false for the whole meeting.
- *Not every output that plays something.* Programs such as SteelSeries Sonar play into virtual
  outputs and from there to a real one. Recording them all would give each voice twice, a little
  apart. Following both defaults has the same fault in one case: the ordinary default is virtual, and
  it plays on into the default for calls. Before this change, that recording was good. It was judged
  rarer, and less bad, than a call with nobody in it.

**A call on an output chosen by name** still isn't recorded. The recorder now notes when it last heard
a sound from the outputs. After two minutes without one, the screens stop claiming to record the
other participants and say what to check. It isn't put as a fault, because people who listen look the
same. The two minutes start over while the default output can't be recorded, because its silence says
nothing about them then. Meetings has the advice, and it promises that a recording follows the default
output only on Windows, where that is true. Asking the call detection first was rejected: it doesn't
run during a meeting, and doesn't know calls in a browser.

- *Tested* with simulated outputs, and by opening this computer's real outputs without starting them.
  Here the two defaults are different outputs, a laptop's speakers and a monitor, and both opened.
- *Measured* on the same computer: recording the output for calls doesn't make Windows turn other sound
  down, as it does by default when a call starts. A test program listened for Windows' own notice of it.
  A silent stream played on that output gave the notice each time, and a loopback recording of it never
  did, two rounds of each. It opened the outputs as the application does, but was not the application.
- *Not tried* with a call on two real outputs.
- *Not known.* Whether opening a Bluetooth headset's output for calls makes Windows switch the headset
  to its call mode, with poorer sound. An idle output delivers nothing (KNEG-38), which suggests that
  recording doesn't start the device. That is an inference. `BENCH_CHECK.md`, item 17, has the check.

## 2026-12-31 — Speech has no default destination

The review of 2026-12-31 found that the speech router read "nothing chosen" as OpenAI, as upstream
does. A key saved for summaries was then enough to send dictations and imports there, while Settings
said that saving a key sends nothing, and `NETWORK_BOUNDARY.md` that nothing is sent unless the user
configured it or asked for it (KNEG-798). Both routers now refuse with `NothingChosen`. The text router
had the same default, but no screen could reach it: cleanup never saves a blank provider without a URL,
and summaries refuse one.

**The upgrade.** Refusing alone would have stopped dictation for everyone who relied on the default.
Migration 0032 therefore stores OpenAI as the choice for a profile whose setting names no service, if
its history holds text from OpenAI or a file was imported through it. Two other ways were rejected:
- *Going by the saved key.* That is the fault itself: the key can be there for summaries.
- *Doing it in the application at each start.* A history imported later would then count as a choice.

Only dictations made here are proof. They have the `route_kind` `dictation`, which OpenWhispr never
writes, and the importer copies the column as it is. OpenWhispr also names OpenAI for uploads that went
to other services. The first version of 0032 counted those rows, and a review of the branch found it.

What it can't see: with history off, or cleared, and no import, there is no proof, and the person has
to choose once.
Dictation says so before the microphone opens. Privacy and the other places that name the destination
say that audio goes nowhere until a service is chosen, not that the destination is unknown.

"Stop and use a provider instead" could end in the same state, for anyone who had never chosen a cloud
service. The second half is now refused. The engine has stopped by then, and dictation starts it again
when it needs it. The button also showed when the Whisper engine ran and dictation used Parakeet or
went elsewhere, for instance after a meeting. Pressing it then moved dictation too. Now it only stops
the engine there, and says so.

**A failure nobody could read.** For that refusal, `dictation_use_local` got a structured error, and
its wrapper in `ipc.ts` didn't unpack it, so every other failure of it would have read "[object
Object]". No type shows this, because a rejected promise has none. `tools/command-audit/generate.mjs`
now fails when a command that returns `ActionError` has a wrapper without `actionFailure`. It was the
only one of eight.

Tested on databases made with the migrations before 0032. Not tried in the application itself.

## 2026-12-31 — Six more models leave the registry

Six more rows in `RETIRED_REASONING_MODELS`, from the pages of OpenAI, Anthropic and Groq read the
same day (KNEG-797). The table is in `INTEGRATION_PARITY.md`. Sonnet 4.5 and both Compound models were
already shut down and still offered.

**Two choices differ from the provider's advice, or have none to follow.** Anthropic names Sonnet 5.6
and Opus 5.6. The application reaches Claude through the OpenAI-compatible endpoint, where Claude 5
and later always think and `reasoning_effort` is ignored. Thinking counts against `max_tokens`, which
cleanup sizes for the text alone. So the replacements are Sonnet 4.6 and Opus 4.8. Groq names nothing
for Compound, so GPT-OSS takes its place.

**GPT-OSS on Groq can't stop reasoning either.** Groq's documentation lists `low`, `medium` and `high`
for it, uses `medium` when nothing is said, and refuses `none`. The application said nothing. Cleanup
now asks for `low` and allows 1,024 tokens more, as it already does for GPT-OSS on this computer. Not
tried with a real key. This is Groq's part of KNEG-748. Gemini 3, servers people run and Berget remain.
Berget's only text model is the same GPT-OSS 120B, and whether it takes `reasoning_effort` isn't known.

- *Documented, not tried.* No request was sent to any of the replacements.
- *Believed, not fixed.* `claude-fable-5`, `claude-sonnet-5` and `claude-opus-5` are offered already,
  and by the same reasoning cleanup with them can spend its whole limit on thinking and type the raw
  text. It needs one try with a real key.
- *Next.* Sonnet 4.6 is promised only until 2027-02-17. `whisper-1`, `gpt-4o-transcribe` and
  `gpt-4o-mini-transcribe` shut down on 2027-02-26 (KNEG-749).

## 2026-12-29 - Correcting the speaker on selected lines (KNEG-578)

A speaker rename affects every line with the label. When two people share one label,
the reader needs to move individual lines. The line's `speaker` remains the value used by
search, export, the local API and summary generation. An optional `detected` field holds
the prior attribution. This preserves existing readers and requires no schema migration.
Added speakers have distinct `added_N` identifiers so a future analysis cannot allocate
the same number. Keeping the row count and order preserves summary reference indices.

The write checks all selected rows against the displayed text and speaker IDs under
one write lock. It also checks the viewer's size limits before commit. An imported row
close to the page limit can grow beyond it when the old speaker is retained. A failed
validation rolls back the transcript, mappings and any changes triggered by the write.

When labels run again, the visible correction remains and Restore uses the latest
detected speaker. A previously typed name on a line keeps priority on restore.
A whole transcript replacement has different row identities and still needs explicit
confirmation. A speaker edit invalidates a pending replacement. Known Voices filters
both ends of a move before matching or learning a sample.

The Windows integration trial exercised in-memory and on-disk databases, mock Tauri IPC,
headless Edge fixtures and the installed diarizer with test audio. The original meeting
still needs a listening check in the native application.

## 2026-12-29 — The Linux desktop shares one patched D-Bus client

The weekly audit flagged both copies of `zbus` for [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html).
The desktop portals and Tauri's single-instance plugin now share `zbus` 5.19.2.

Updating the portals alone left `zbus` 4 in the lockfile. The `crypto-rust` feature of
`keyring` 3 also pulls in its unused async backend during dependency resolution. Dropping
that feature would have disabled session encryption. The standalone Secret Service adapter
keeps the same synchronous `dbus-secret-service` client and encryption. Specifying
`target=default` preserves the identity of entries the app wrote with `keyring` 3.

In a disposable GNOME Keyring, the old and new builds could read and delete each other's
synthetic credentials, including split values. Updating a slot left a second entry with the
same service and username under a different target untouched. The weekly audit passed
locally with the existing exceptions unchanged.

## 2026-12-28 — The faults the full review ranked highest (KNEG-731 to KNEG-751)

- **A download ended after five minutes in total.** The limit meant for ordinary requests also ran
  while a file was still arriving, so a 6.2 GB model needed 165 Mbit/s and every new try was cut off
  after the same five minutes. Each download request now has two minutes to connect and receive
  headers, including after a redirect, and two minutes for each further chunk. Separate clients
  built with the same network rules avoid inheriting the ordinary ten-second connection timeout
  (KNEG-788). Giving up costs the whole download because nothing resumes. Sleep or a closed
  connection can still interrupt it. Local tests cover stalled TLS, steady transfers and mid-body
  silence. No real model was downloaded on a slow line.
  - The old limit also ended the wait of a dictation while the speech engine is replaced, which
    takes as long as its download. That wait now has its own five minutes. The recording is then
    kept for another try.
- **Uninstalling from Windows removed the application and then failed.** An NSIS program keeps its own
  file open until it ends. The helper started the installed `uninstall.exe` in place, so it could not
  move itself, and stopped after the application was gone but before the entry and the shortcuts
  were. The helper now runs a copy, beside the original in the folder that only administrators can
  change. A new folder under Program Files was rejected: it adds ways to fail after the person's
  data has been deleted. The installer does the same with an older version's uninstaller, from its
  protected staging folder. Going back to v0.2.0 with its own installer still starts ours in place,
  so the script now checks that it can move before it deletes anything. *Checked* with real
  uninstallers built from the generated script, in temporary folders: the old script fails there in
  the way people met. The tests before used a dummy file, which nothing holds open. *Not tried* on
  an installed copy, or with the administrator prompt.
  - Setup won't use the older version's folder when it is missing, or when ordinary users can change
    it, which v0.1.x and v0.2.0 allowed. Its message says which choice to make, and to pick a new
    folder under Program Files, since the next page starts with the refused one. Someone who goes on
    from there has installed it, so Setup then ends with exit code 0. *Checked* by running those
    lines of the script with a stand-in for the check. The old program stays in its folder.
- **The other participants went missing when the sound output changed.** A meeting listened to the
  output that was the default at Start. Windows leaves it there when the default moves, and an idle
  output delivers nothing, so nothing reported an error. After each drain the recorder now looks
  whether it records the output that is the default, and opens that one as well if it doesn't.
  - Added, not swapped: a call can stay on the output that was chosen in the call app. The cost is
    that sound on two recorded outputs at once is in the recording twice. For the same reason an
    earlier output is opened again when its capture has ended, after a reset for instance. It is
    known by its ID, which the vendored cpal now gives. Its name won't do: two monitors of the same
    make can share one.
  - Each output has a thread of its own that opens it, keeps it and looks a few times a second which
    output is the default. The first version asked the sound system from the recorder's thread, which
    also writes the file and answers Stop. A driver that never answers would have stopped all of it,
    the microphone included, while the screen still said that it was recording. The recorder now
    waits two seconds for an output to open, and one for it to close. At Start both devices get eight
    seconds together, and the output at least one of them. Then it goes on, and the thread does the
    rest when the driver answers. Nothing is recorded from an output after Stop, open or not.
  - An output whose driver hasn't answered isn't asked again, so that threads don't pile up. Other
    outputs can still open. On Windows the recorder registers the endpoint ID before reading its
    friendly name and before looking up a known output again (KNEG-781). A test stalls the name
    lookup while another output opens. A real driver hang has not been observed.
    Once it has opened it is recorded too, whichever output is the default by then. A second version
    forgot it when the default had moved on. One that was asked for at Start is let go instead: that
    meeting records only the microphone.
  - Sound on a new output is placed where the microphone is (`MixFeed::due`). The mixer alone does
    that only after a whole silent second.
  - An output that can't be opened is tried again after each of the first three drains, then after
    every fifth, and reported as lost from the third on. One that is opened counts as missing until
    the drain after, because only then it shows whether it really started. The screens say that the
    current output isn't being recorded, not that system audio stopped, since an earlier one may
    still be. They take it back when it works again, and the note keeps the times.
  - An idle capture gets no signal, so it might never learn that its device has gone. The vendored
    cpal now asks once a second.
  - Rejected: Windows' own notifications about devices. They need new unsafe code, and the recorder
    thread would still have to act on them.
  - *Not done:* an output that was never the default. Windows can capture everything the computer
    plays, whichever output it is on (process loopback), which needs new unsafe code. *Checked* with
    simulated outputs through the recorder's own thread, and by opening this computer's real output
    twice without starting it. *Not tried* with devices that come and go, nor with a driver that
    really hangs.
- **OpenAI's answers stopped before the recording did.** OpenAI gives GPT-4o Transcribe and GPT-4o
  Mini Transcribe 2,000 output tokens per answer, and people report that the text just ends there,
  after 8 to 10 minutes of speech, in an ordinary 200. Recordings were only cut at 25 MiB, which is
  13.7 minutes, so a long one could lose the end of every full part and still be saved as complete.
  - These models now get 250 seconds at a time: 2,000 tokens at 8 a second. The reports come to 3 or
    4 a second. Twice that leaves room for fast speech and for languages that need more tokens for a
    word. The 8 is a judgement, not a measurement.
  - OpenAI says how many tokens an answer holds. One at the limit isn't taken as complete: that part
    is sent again in halves, cut in a pause. If a stretch under a minute still fills the limit, the
    whole fails and the recording is kept.
  - More parts also mean more places to go wrong. People report that these models stop at a pause or
    invent words where nobody speaks, and nothing in the answer shows it. A part without speech is
    still sent: a wrong guess about silence would lose four minutes of speech.
  - `route.rs` recognises `gpt-4o-transcribe` and `gpt-4o-mini-transcribe` at any address, including
    the `openai/` namespace and `-YYYY-MM-DD` snapshots. Private deployment names have no inferred
    limit (KNEG-784). A registry entry would miss snapshots and alternate addresses. OpenAI's own
    `chunking_strategy` is unused because the documentation leaves the per-part limit unclear.
  - *Rests on* OpenAI's pages and other people's reports. *Not tried* with a key.
  - OpenAI shuts down both models and Whisper on 26 February 2027, according to its page of
    [deprecations](https://developers.openai.com/api/docs/deprecations). Nothing here replaces them
    yet (KNEG-749).
- **Local models that reason first left cleanup without an answer.** `llama-server` lets a model
  reason whenever its chat template can, and the reasoning counts against the reply's limit. Cleanup
  and summaries ask for no reasoning, but the local route dropped that. It affects 18 of the 35
  local models, judged by their templates and model cards.
  - *Measured* on the pinned b9763 with the application's own cleanup request, sent by a script, one
    run each: Qwen3.5 2B and Qwen3 1.7B lost 6 of 6 cleanups after 12 to 21 seconds, the whole limit
    spent on reasoning. With `enable_thinking: false` all 6 were answered in 1 to 4 seconds. Not
    every answer was good: Qwen3 1.7B left one sentence almost as it was and dropped the last word
    of another. *Read, not run:* summaries, anything inside the application, the larger Qwen models,
    Gemma 4, GPT-OSS 20B and LFM2.5 8B MoE.
  - Each local request now carries one word in `chat_template_kwargs`: `reasoning_effort: "low"` for
    the two models that can't stop, `enable_thinking: false` for all others, so Qwen gets exactly
    the request that was measured. The registry's `supportsThinking` isn't used: it misses nine of
    the 18. The two that can't stop also get 1,024 tokens more, which is a judgement. It goes by the
    selected model. Cleanup switches to it while holding the request lease and checks the server's
    model again before sending text (KNEG-780). If switching fails or exceeds the preparation
    deadline the dictation keeps its original wording. The menu names the two reasoning models.
  - It is said in the request and not when the server starts. A later `llama-server` that doesn't
    know the option wouldn't start. The price is that a field a later one ignores fails silently.
    `thinking_budget_tokens` was rejected: it does nothing for GPT-OSS, and unfinished thoughts could
    then be inserted as the cleaned text.
  - LFM2 2.6B reasons for some prompts, according to its model card, and writes that into the answer.
    Cleanup now throws such a reply away and inserts the text as it was said. *Read, not tried.*
  - *Not changed:* Google's Gemini 3 models, Groq's GPT-OSS models and a server the person runs. All
    can fail the same way (KNEG-748).
- **A full disk was first mentioned at Stop.** A failed write was logged and counted, and nothing on
  screen said so while the meeting ran. The page even said "Recording continues". The recorder now
  publishes whether the file can be written, beside the captures that stopped: why it fails, how
  much has been lost so far, and how many minutes there is room for when that is under an
  hour. The meeting window, Meetings and Home say it.
  - Recording goes on after a failed write, which answers KNEG-626. Each second is tried again, so
    freeing space is enough. Stopping would lose what could still be recorded.
  - A minimised meeting window comes back when saving stops. It lies on top of everything else, so
    it waits five minutes before it does so again, and then only if the audio still isn't being
    saved. *Read, not tried:* on Windows it shouldn't take the keyboard from another application,
    because tao shows this window without activating it (the KNEG-298 entry). It may take it from
    KnegisWhisper's own main window, so its minimise button gives up the keyboard. Otherwise the
    next space typed there could hide the window again.
  - A meeting doesn't start with room for less than five minutes. During a write failure all three
    views show the reason, the loss and any space estimate under an hour. The API counts every failed
    write. A gap without samples keeps the warning until a real write succeeds or the recorder
    confirms that the microphone is missing. The latter gets its own warning.
    The windows refresh the loss about every five seconds, with the changing figures outside
    the panel's live announcement. When saving works, the small window warns only under ten minutes
    so the warning leaves room for the capture and caption status (KNEG-783).
  - A start that fails after Record was pressed on a meeting offer now leaves the offer on screen,
    which says why. It used to hide the window with the reason in it.
  - *Checked* with made-up write errors and made-up free space, through the recorder's own thread.
    *Not tried* on a disk that is really full.
- **Accounts with å, ä or ö in the folder name.** Their models are in a private folder in
  `%ProgramData%`, which the application holds open so that nobody can replace it. The handle also
  refused writing, and Windows then refuses to move a file into the folder, the application's own
  finished download included: error 32, after the last byte. It now allows writing, as the handle
  for the database copy already did. The access list still decides who may write, and the folder
  still can't be replaced.
  - The models of 0.2.0 are in a folder every account can write to, so nothing there is trusted.
    **Install** copies one and uses the copy only if it matches the pin. That covers Whisper and
    text models. The others are downloaded again. Parakeet and Nemotron are four files each, up to
    about 680 MB a model. The speaker models are 27 and 6 MB, and the larger one isn't the one 0.2.0
    used. Another account can hold a file there so that opening it never returns, so after 30
    seconds the model is downloaded instead.
  - A folder that can't be used no longer ends the start. Each use of a local model gets the reason
    instead, and Diagnostics shows it. Only success is remembered, so a repaired folder works
    without a restart.
  - The folder for temporary audio no longer ends the start on Windows either, and is tried again
    each time it's needed. Until it works, nothing can be imported, Parakeet and the streaming
    model don't work, and long recordings are sent to Whisper whole. macOS and Linux still refuse
    to start without it.
  - Recordings stay in the profile, and the speaker program couldn't open them there, so speaker
    labels never worked on such an account, in 0.2.0 either. It is now started in the recordings
    folder and gets only the file's name. *Measured* with the program itself and a recording of six
    seconds, in folders named `Håkan` and `Ωμέγα 日本`: the full path fails, and the name gives the
    same answer as in a plain folder. The application's own code gave that answer too, in a test
    that is run by hand. A temporary copy was rejected: it takes 115 MB for an hour, and it is the
    whole meeting a second time.
  - *Checked* with tests that use such a profile name in temporary folders. *Not tried* on a real
    account with such a name.
- **Search by meaning held the write lock for seconds, every minute.** Its clean-up was one `DELETE`
  whose condition read a note's whole transcript again for each of its rows, and a `DELETE` takes
  SQLite's only write lock before it knows whether there is anything to remove. A read that measures
  each transcript once now finds what is stale, and the lock is taken only when there is something to
  remove, for at most 500 vectors a pass.
  - *Measured* with the application's SQLite 3.46.0 and nothing to remove, one run each: a meeting of
    3,600 lines went from 1.1 seconds to 3 ms, and one of 7,200 lines from 7.8 seconds to 6 ms.
    Removing 500 vectors took 6 to 20 ms. The meetings were invented. *Not tried* with a real
    library.
  - Several rounds in one pass were rejected. SQLite has no queue for the lock, and a waiting save
    may ask only every tenth of a second, so rounds back to back hold it up like one long write.
  - Skipping the clean-up while no `updated_at` has moved was rejected too: moving a note to Trash
    leaves `updated_at` alone.
  - A note that comes back from Trash between the read and the delete can lose its vectors. The pass
    that follows makes them again.
- **Naming a speaker was slow, and a search could stop working: one cause.** Migration 0030, which
  is in no release, turned on the option `secure-delete` in the search indexes, so that deleted
  words leave them at once. Every later change to a note then cost many times more, and the bundled
  SQLite, 3.46.0, can misread the option once the places of one word in one row take 128 bytes: when
  the row is written again, the old entry stays. That was *measured* from 64 times in a long
  meeting, and from 126 when the word comes every few words. After a generated meeting of an hour was
  renamed and then deleted, every search for "the" failed with "database disk image is malformed"
  (KNEG-750). SQLite's check also calls a sound index damaged with this option. The copy made before
  an upgrade must pass that check, so one deleted dictation was enough for the next upgrade to
  refuse to open the database. Migration 0031 turns the option off and makes the indexes again. A
  permanent deletion now merges the affected indexes before the row deletion commits (KNEG-779).
  If that fails the row remains, along with any recording, and the caller gets an error. Emptying
  Trash does this per note. The checkpoint and removal of pre-upgrade copies still follow commit.
  A damaged search index no longer stops an upgrade.
  - *Measured* before the transaction change with generated meetings of 9,000 words, comparing
    schemas 30 and 31 in a library of 60 hours, naming a speaker 84 and 8 ms, saving a note 33 and 3 ms, 24 names at
    once 3.1 and 0.2 s, Delete forever 66 and 78 ms. With 200 hours, Delete forever took 101 and
    192 ms.
  - *Checked* also with random edits and deletions, comparing each search with an index made anew.
    With the option, both runs on a small library gave wrong answers. Without it none did.
  - The first version only merged, and that isn't enough. FTS5 drops the marks only when it writes
    the last level of an index. After a save or a deletion larger than what was indexed before it, a
    long meeting or Clear history for instance, it writes a lower one and copies the marks with their
    words. The next merge finds one part and does nothing. Such an index is now made again. So is a
    damaged one, which ended the merge before the others had their turn. Comparing searches couldn't
    show any of this, because a marked word isn't found.
  - *Measured* in the application's code by looking for each deleted word in the file, in 24 runs of
    random use: words stayed after 44 of 499 deletions with a merge alone, and after none now.
    Making both note indexes again took 1 s in a library of 200 hours. That is rare there: in 142
    deletions from generated libraries of 20 and 200 hours, no index with anything in it needed it.
  - Keeping the option and writing the old and the new row in separate steps was rejected. It passed
    the same test, but every trigger would need it, the cost would stay, and SQLite has corrected
    more faults in the option since.
  - Text that an edit replaces can now stay in the index, marked, until something is deleted for
    good. SQLite's own merges mostly copy it along.
  - *Found* on the way, and older than this change: SQLite can leave a copy of a deleted line in the
    unused part of a page (KNEG-751).
- **After a file was copied, no dictation was inserted.** Since 26 November the clipboard isn't
  borrowed when it holds something that can't be copied aside. Some pictures are like that, and for
  them the text is typed directly. A copied file only got a refusal, with a message that the
  clipboard was busy. The text is now typed whenever the contents can't be copied aside, also when a
  program announces text but doesn't hand it over. Copying the file's formats aside was rejected:
  several belong to Explorer, and nothing says that they mean the same when another program puts
  them back. So was pasting anyway, as v0.2.0 did: the dictated text then took the file's place.
  *Still refused:* text with line breaks or tabs, because a typed Enter can send a message, text of
  more than 16,384 characters, and any text while Ctrl, Alt, Shift or the Windows key is down or
  when another window has taken the focus. The message now says that the clipboard had to be kept and
  that typing wasn't possible, in general terms, because the formats don't tell what was copied.
  *Not changed:* a clipboard with text is still borrowed, so a file or formatting beside the text is
  lost. *Checked* on a private clipboard with a list of files: the contents stay, and typing is
  asked for once. A stand-in takes that call, so no key is sent. *Not tried:* a file copied in
  Explorer itself, or the typing in another program. If the cursor isn't in a text field there, the
  typed letters can work as shortcuts, which a paste doesn't do.
  - The clipboard test makes a hidden window station of its own and refuses one that exists. A
    running browser can hold that one, as Edge did here in the background. The checks above used a
    temporary copy of the test that joined it while its clipboard was empty.
- **An export to a USB stick was refused, and each try left an empty folder there.** On Windows an
  export is written in a folder limited to the person's account, and the limit is read back. FAT32
  and exFAT store no access lists, so that could never succeed, and the way out skipped the
  clean-up. Windows is now asked whether the drive stores them. Where it doesn't, the file gets the
  access of its folder. The clean-up now also runs when making the folder fails, on every system.
  - Replacing a file there had two more faults behind the first. FAT makes a file's number from its
    place in a folder, so the file that was moved aside looked like another one. When the number no
    longer matches, the handle from the selection is now asked for the new one. A deleted file also
    keeps its name there until the last handle to it closes, and the last one was ours. It is now
    closed before the file is deleted.
  - *Seen* on the share that WSL offers, the one real place without access lists that was at hand.
    It deletes by the name a handle was opened with. With our handle still open, the old file
    stayed and the new export was deleted, though the export was reported as saved. The first
    version of this fix did that, and every ordinary test passed.
  - Every network share is treated the same way. The computer behind it may not know this account,
    and then the list can shut out whoever made the file. Trying the list first and going on without
    it was rejected: it can leave a folder there that the person may not remove, and on this
    computer's own drives it would turn a refusal into an open file. The price: on a share that does
    know the account, as inside a domain, the file is now as open as its folder, as in v0.2.0.
  - Windows is asked by drive letter. A folder that is a link or a mounted drive is refused already,
    so the letter names the right drive.
  - Every folder above the chosen one was held open too. On many company shares a person may only
    pass through those to reach their own, so the export failed there. Such a folder is now left
    out, unless it is seen to be a link. A first version left a closed link out as well, and whoever
    made it could have pointed it elsewhere while the export was written. A link inside a closed
    folder can't be seen, and refusing whatever can't be seen would refuse two closed folders in a
    row. Windows doesn't rename a folder while one in it is held. A Samba server before 4.22, as in
    many NAS boxes, does unless `strict rename` is on.
  - The same goes for a file chosen for import. Some shares also can't give its resolved path below
    such a folder, Windows Server 2016 and older according to Microsoft. The chosen path is used
    then.
  - *Not changed:* on macOS and Linux such a folder still stops an import, and an export from the
    dialog, because each folder above is opened for reading there (KNEG-771).
  - The application holds the folders above its own data as well, and that refused writing. While it
    ran, no program could rename a file directly in the home folder, and since `f34f231` an export
    there failed for the same reason. Those handles now allow writing. The folder for temporary
    audio still refuses it.
  - *Rests on* Microsoft's pages for FAT32, exFAT and shares. *Checked* with tests that stand in for
    a drive without access lists and for a number that no longer matches, and on WSL's share with new
    and replaced files, from the dialog and from the command line, also below a folder closed to the
    person, where it gives no resolved path either. *Not tried* with a real stick, or a share on
    another computer. The ignored test in `kw-security` does that, see `DEVELOPMENT.md`.
- **A file chosen for import stayed open until the application quit.** What lets an import read a
  path also holds the file open, so that the file imported is the one that was chosen. Only a 33rd
  choice ever ended that, so a USB stick couldn't be ejected and a deleted recording kept its space.
  It now ends when the import has succeeded, when another file is chosen in its place, or when the
  page or the window closes. A failed import keeps it for the next try. Not in v0.2.0: the open file
  came with `f34f231`.
  - Nothing told Rust that the page had closed, so there is one new command, `release_import_files`.
    An import that is running has its own hold until it has made its private copy, so leaving the
    page doesn't disturb it.
  - Closing the window only hides it. Each pick has a release ID so the page can let go of an
    unused recording or database while keeping the one being imported available for retry. A late
    release cannot close a new selection of the same file (KNEG-786). The dialog
    now belongs to the window, which on Windows can't be closed or used while a file is being chosen.
  - Remembering the file's identity and opening it again was rejected. An identity is only certain
    while the file is open, as the notes in the `same-file` crate say, so another file could pass as
    the chosen one. A time limit was rejected in the KNEG-80 entry, for reasons that still hold.
  - A reload of the page runs no clean-up, and the installed application reloads with F5. So the main
    window also lets go when it starts.
  - *Not done:* a shared folder with recordings. Its file stays open from the preview until the
    person imports or cancels, also while the window is closed, because the recordings are copied
    only after the confirmation.
  - The tests look at the hold itself. *Not tried* with a real USB stick.
- **Quitting during a download left its file for good.** Each download has a folder of its own and
  removes it when it ends, but Quit and a crash end the process first. A folder can hold 19.8 GB,
  each new try made another, and nothing looked for them. The start now finds them while it holds
  the lock on the data folder, before anything can begin a download, and removes them in the
  background.
  - That lock covers one profile, and a test profile often borrows the installed application's
    models through a link. So a download also holds a lock in the folder it downloads into,
    `model-downloads.lock`, and nothing is removed there while one does. Another account that uses
    the folder may only read that file, which is enough for the lock. Going by age was rejected,
    because a download may now take hours.
  - Startup resolves a shared models folder once and skips links under it. It checks generated
    names and contents for models and Known voices. Both require a marker written in a new
    folder under the download or installation lock. Unmarked folders stay, including older
    Known voices stages, development downloads and downloads on drives without locking.
    The background job checks that the folder, marker and files are still the ones found at
    startup before removing any payload. It checks each file again at removal and deletes
    only individual files and empty folders (KNEG-778).
  - For 0.1.1 and 0.2.0 it recognizes only the exact partial filenames in the folders those
    releases used. The Sherpa archives and Pyannote partial date from 0.1.1. On Windows an
    open file stays. An account with å, ä or ö in its folder name had its files in the shared
    folder, where they stay, like its models.
  - Parakeet, Nemotron and Pyannote Segmentation keep their unfinished folder until the same model
    is installed again, as before: its name is fixed, so a late removal could hit a new download.
    The same goes for tools such as ffmpeg.
  - *Checked* with small files, one test ending a real process. *Not tried* with a real download, or
    with 20 GB on a slow disk.
- **Live captions stopped after 10,000 messages.** The live limit counted every message a cloud
  service had sent, previews included, and gave nothing back, while the page still said that the
  captions were running. *Estimated* at about one message a word: an hour of talk with OpenAI, hours
  with Deepgram. The recording and the saved note don't go through that limit. In v0.2.0 only
  Deepgram had it. The others got it with `f34f231`.
  - The limit is now on what waits. `kw_meeting_core::live` charges an event when it is sent and
    gives the charge back when it is taken, so neither a client nor the pump can forget to. The
    numbers are the same, 10,000 events and 16 MiB, and the local clients now have them too.
  - The warning in the log comes once until everything waiting was taken. Before, the next event let
    in ended a stretch (KNEG-109). A full stream lets one in for each one taken, so that rule would
    log every time.
  - No new notice. A pump that stands still takes no audio either, so the audio feed is full within
    seconds, long before 10,000 ordinary captions wait. When the pump runs again, the feed ends the
    cloud captions with its own notice.
  - Given up: the old total also limited how much a service could push on to the two windows. The
    pump hands each caption straight to `window.eval`, which has no limit of its own. The local
    clients have always reached the windows that way.
  - Rejected: a channel with a fixed number of places, because it counts events, not bytes, and one
    message may be 1 MiB. Letting every final through a full channel, because a service that sends
    only finals then has no limit. A notice at 10,000, because it announces the fault and keeps it.
  - *Rests on* tests with invented messages. No meeting of that length was run against a service.
- **Find in a long transcript often went back to its first match.** Where a new query starts is
  found by halving the matches, which needs every match after the right one to answer yes. Since
  `f34f231` a long transcript is drawn a page at a time, and a match on a later page has no line to
  measure, so it answered no. The search ran off the end and fell back to the first match. A match on
  another page now goes by its row, and only lines on the drawn page are measured. Asking the matches
  one by one was rejected: it still finds nothing when the next one is on a later page. Not in v0.2.0,
  which has no pages. Turning a page by hand or clearing Find starts the next query from the
  visible lines. Stepping through matches and refining the query keep the current match.
  While a new search is pending, Enter and the step buttons cannot jump to a match from the
  previous search (KNEG-785).
  The mounted panel test uses simulated pages. A recording stored as one long line still starts at
  the first match within that line.
- **Meetings didn't say that the microphone was lost.** The page built the sentence and showed it
  only when something else was wrong too, such as captions that had stopped. Only the function that
  writes the sentence had a test. The page itself has one now.
- **Local cleanup looked as if it wasn't set up.** The status asked whether a text model was
  running, which was the right question until a dictation could start one (KNEG-724). After each
  start of the application and each idle stop it said "needs setup", greyed out **This computer**
  and turned a fully local setup into "Unknown". It now asks what summaries ask: are the text
  engine and the chosen model installed? If another model happens to be running while the chosen
  one is missing, the running model cannot substitute for the one the person chose. The
  installed models come first in the list, since the first one is used until somebody chooses.
  *Not tried* in the window.
- **The cleanup menu could show one model and save another**, the old provider's after a change. The
  shown one is now saved, also for pairs that v0.2.0 stored. It matters more than before, because the
  stored model is now the one a dictation starts. A provider without a list keeps the stored name:
  Azure goes by its deployment, and Rust refuses a setting without a model. A name typed for the
  person's own server goes when the address does. What isn't repaired is a local model that v0.2.0
  stored because it was first in the list, installed or not: the CHANGELOG asks people to check.

## 2026-12-25 — Smaller faults a person would notice (KNEG-721, KNEG-724 to KNEG-726)

- **A failure nobody saw.** With the floating microphone off, the dictation box closed when the
  recording ended, so a failed dictation left nothing on screen. The box now stays until the text is
  in place, and says why for eight seconds when it isn't. *Checked* in a browser against invented
  data; the window itself, shown and hidden by Rust, was not tried.
- **Local cleanup** worked until the text model had been idle for five minutes and then did nothing.
  It now starts when a recording starts, and a dictation waits at most ten seconds for it before the
  text goes in as it was said. A model that needs longer goes on loading and is there for the next
  dictation. *Measured* with the installed Qwen2.5 1.5B: up after 0.8 to 1.7 seconds in three runs,
  and one sentence cleaned in about 1.2. *Not measured:* a larger model, or the first load after a
  restart. The ten seconds are a judgement.
- **Sleep still ends a meeting.** The permission to record runs out when the recording sign can't be
  confirmed, and `permit.rs` makes that final on purpose. Renewing it was rejected: the devices are
  probably gone after sleep as well, so the meeting could go on recording silence. The message now
  says that the computer slept, instead of blaming the meeting window. "Slept" is inferred from one
  round of the watch taking more than 30 seconds. *Not tried* with real sleep.
- **Search** matched whole words, which hides most Swedish forms: "budget" didn't find "budgeten".
  Each word now finds what begins with it, in the window and in the local API. A word that ends in a
  symbol is still matched whole, because "C++" is indexed as "c".
- **Exported file names** lost å, ä and ö. They now keep letters and digits of any language.
- **The model shown on a service's card** was the first in the list, not the one in use, so pressing
  the button again could change it. The route now reports its model.
- **A change that failed half way** left the page showing the old state. It is now read again.

## 2026-12-25 — Startup and meetings: nine faults (KNEG-713 to KNEG-717, KNEG-720, KNEG-722, KNEG-723, KNEG-727)

- **Startup.** Two clean-ups at the start used `?`, so one locked file or an unfinished folder
  import ended the start. They now log and go on. An import's folder is found from its id, so a
  moved data folder is cleaned too.
- **Final transcript.** The pass over the whole recording only looked for a running Whisper server.
  It now starts one, as dictation, import and live captions did already. After cloud captions, a
  model chosen under Meetings is still not used for this pass: it uses the one dictation remembers.
- **Parakeet.** A recording is sent in pieces of at most five minutes, each its own process with no
  window, a limit of 15 minutes and the job that ends it with the application. *Measured* with the
  installed model on the fixture sentence repeated with a second between: 16 minutes, where one run
  crashed, gave all 131 sentences with the timings in order in 3 min 43 s. The cut uses the
  splitter written for upload limits. No overlap: a cut without a pause can cost a word.
- **xAI.** The address was OpenAI's. `/v1/stt` answers 401 without a key and the old one 404. Their
  page also asks for the recording last in the form, so every provider client now sends it last.
  xAI's documentation moved to `docs.grok.com` and names `api.grok.com`; both hosts answer, and
  ours stays `api.x.ai`, the one `NETWORK_BOUNDARY.md` lists. *Not tried* with a key.
- **Deepgram.** `KeepAlive` goes out after four seconds without audio, also in a paused meeting.
  Deepgram closes at about 12. *Reused* from their page, *not tried* live. OpenAI's
  connection is renewed before its time limit; no client opens one again after an unexpected drop.
- **Panics.** The release profile aborted, so the recorder recovery of KNEG-116 only worked in
  builds nobody runs. It now unwinds. *Measured:* the Windows program grows from 15.0 to 25.8 MB,
  and from 5.4 to 7.3 MB compressed with LZMA. That was judged worth a meeting that survives. A build
  without `tauri/custom-protocol` can't measure this: it refuses to start, so the optimiser drops
  almost everything and leaves 1.5 MB.
- **Discard could finish the captions first** (KNEG-727). It told the recorder to stop before it told the
  caption service to cancel. If the recorder was quicker, the service was finished normally and its
  last words waited for, in a meeting being thrown away. A test failed on it once in a full run. With
  60 ms between the two steps the old order failed 5 of 5 times and the new one 0 of 5. The order
  was there before this branch.
- **"database is locked".** Nine transactions read before writing, one more than the review found
  (`prune_calendars`). They now start with `BEGIN IMMEDIATE`. A test holds the lock through each
  dictionary write. The other four have the same change without a test of their own.

## 2026-12-25 — Who can open the data, and what deleting leaves (KNEG-709 to KNEG-712)

- **The data folder inherited its access.** On the development computer a sandbox group and
  accounts that no longer exist could change the database, the recordings and the helper programs.
  Every start now limits the folder and reads the result back. Refusing to start, as macOS and
  Linux do, was rejected for Windows: a drive without access lists would lock people out of their
  own notes. *Not covered:* the installation folder, the webview's folder under LocalAppData, and
  an account that may change the folder above.
- **Deleted text stayed.** SQLite marks freed pages and FTS5 marks deleted entries; neither removes
  them. `secure_delete` now does both, a permanent deletion empties the write-ahead log, and an
  existing file is rewritten once. The tests search the raw bytes, and fail without each part.
- **A copy before an upgrade was kept for good**, with everything deleted since. It now goes after
  14 days or at the next permanent deletion. So after deleting something there is no way back to
  the older version with that copy. Losing the way back was judged better than keeping the text.
- **A rewrite on a shared pool breaks another connection's next statement.** `VACUUM` with four
  connections open gave "no such table: notes" in 48 of 500 openings of a new file, and in none
  without it. Nothing was lost; the connection had an old view of the file. The upgrade now has its
  own connection, closed before the pool opens: none in 500.
- **Audio after a crash.** The scratch folder was only cleaned by the work that made the file. The
  development computer had a recording of 162 MB from 31 August in a folder no version has used
  since November. The next start removes such files, by exact name.

## 2026-12-25 — Work that was lost while dictating (KNEG-705 to KNEG-708)

- **The shortcut after Win+L.** The lock screen takes the release of a key without telling the
  hook, and a key believed held blocks every other shortcut. The watcher now asks Windows before
  each press. *Rests on* a probe that hides releases from the real hook; no real lock screen was
  tried.
- **A failed transcription lost the dictation.** The recording is now kept in memory, not on disk:
  a file would be a new copy of somebody's voice to protect and remove. The cost is that quitting
  loses it. A retry is offered for copying and never pasted, because the window it was meant for
  may be gone.
- **Uploads over 25 MiB** are cut in a pause and joined. One failed part fails the whole.
- **Cleanup** pasted a reply that had hit its token limit as if it were everything. A reply must
  now say it is complete. The limit is still 4,096 tokens, so a very long dictation stays
  uncleaned.
- **A lost microphone** was only in the log. It is now said wherever the recording is shown, and in
  the note. *Believed* from reading the vendored cpal: no real unplug was tried, and nothing opens
  the device again.

## 2026-12-25 — Pull requests now run the whole contract list (KNEG-704)

`ci.yml` had its own copy of the contract steps, without two that the release has. It now runs
`tools/release/contracts.mjs`, the same list as the release. Whether those checks must pass before
a merge is a GitHub setting and the owner's decision (KNEG-718).

## 2026-12-22 — An import no longer mistakes a busy database for a changed one (KNEG-703, KNEG-584)

CI on PR #81 failed one test, and the hosted browser checks failed one. Neither came from the pull
request's changes, and both were races a slow machine exposes.

- **Database import.** SQLite starts a checkpointed `-wal` file over from its first byte and keeps
  its length. `copy_database_snapshot` compared the whole file before and after copying, so writes
  inside the old length looked like another file. It now compares the 32-byte header, which SQLite
  replaces before it overwrites a frame. Frames written during the copy are whole or fail their
  checksum. The main file is still compared in full. *Rests on:* a new test with a steady writer,
  failing 5 of 5 before and passing 30 of 30 after, with an integrity check on every copy. No
  import from a real, running application was tried.
- **`notes-library-counts`.** Its reload waited for a title bar and could find the old page's. It
  now uses the shared `reload`, which waits for the new page. With the CPU slowed 12 times, the old
  wait used the wrong page in 3 of 6 tries and the helper in none of 6.

The fixed `meetings-calendar` passed in that hosted run (50925657990), which passed 60 of 61.

## 2026-12-22 — A Codex review of the eight-issue round found two gaps, both fixed (KNEG-607, KNEG-615)

The review covered `8bcee76` to `e24011a` and returned two findings. Both were right.

- **A read could outlive its screen's effect.** In the update window and Diagnostics, the shared
  listener guard covered the event but not the first read. React replays effects in development, so
  the first run's read could then replace a newer result. Diagnostics had that guard until `5328fe0`
  removed it. The title bar had the same gap for a failed read only, found while checking the other
  converted screens. A test replays the effect for the first two and failed without the fix.
- **A failed checkpoint lost its cause.** Deleting a recording first flushes the note to disk. A
  database error there came back as an ordinary refusal and was not logged. The sentence is the same
  as before; the error is now `NoteError::During`, and the log keeps its kind.

The reviewer could not run the Rust or frontend suites.

## 2026-12-21 — notes-core no longer returns string errors (KNEG-615)

The last public functions that returned `Result<_, String>` were in `correction`,
`recordings::ownership`, `recordings` (deleting an attached recording), `transcript_page` and
`sharing`. The first four now return `NoteError`. Sharing has its own `ShareError`, because its file
and package messages (a full disk, a damaged package) are worth showing as they are.

Two things change for a person using it. A database error's own words no longer reach the screen from
these paths: the sentence says what failed and the log keeps the kind of error. Re-transcription used
to drop the cause altogether, and now logs it.

The other half of the issue, `transcription-core`'s string errors, is not done.

## 2026-12-21 — A failed attachment no longer leads to a second note (KNEG-625)

Where the early save at Stop had not happened and the note could not be saved with its recording, it
was saved alone, and Recover then made a second note. It is now saved with a claim on the recording,
as the early save is, so Recover completes that same note. The cost, accepted by the owner: the note
gets no summary and no speaker labels until Recover is pressed. Its recording details and the
Meetings page both say so, and the page no longer suggests Attach recording there, which the claim
refuses.

If the claim can't be saved either, the note is saved alone as before, because losing it would be
worse. That takes two database errors in a row and is the one way left to get two notes.

Four sentences assumed that a claimed note meant the application had closed, or that its recording
had never been transcribed. Neither is true here, so they now say only that saving did not finish.

Tested with a trigger that refuses the attachment, through to one completed note after Recover.

## 2026-12-21 — A meeting's hold on the streaming server ends when it is dropped (KNEG-610)

`StreamLease` was a plain number that nine places had to hand back by hand. It now gives itself back
when dropped, as `ModelLoan` does, and the by-hand calls are gone. Two ways out of Start had none and
would have kept the 630 MB model loaded until the application closed: the refusal of a recording path
with no usable name, and a Start cancelled just after the server came up. Both were read from the
code. Neither has been seen to happen.

The release now runs in its own task, because the lock it needs is async. A meeting that starts
before that task runs has a newer generation, so the late release is ignored.

The harness gives every fake provider a lease. One test checks that it comes back after a failed
Start, Stop, Discard and exit, and another that an old lease never releases a later meeting's. Both
fail with the release removed. The real server was not started for this. Moving the runtime into a
crate of its own, the issue's second proposal, is not done.

## 2026-12-21 — 23 of 25 dependency advisories resolved, two recorded, and a weekly check (KNEG-627)

`cargo audit` reported 25 advisories in 11 locked crates. Seventeen went with compatible lockfile
updates (`cookie`, `quinn-proto`, `quinn-udp`, `rustls`, `rustls-webpki`, `serde_json`, `url`,
`webpki-roots`), which also cleared the six yanked versions and two of the three unsound warnings.
The rest needed a decision:

* **`zip` 2 to 9** (six advisories, all in extraction helpers or AES entries). Neither caller uses
  those: both read entry by entry and write through their own checked paths, and encrypted entries are refused in a
  shared folder. Upgraded anyway, since a listed exception has to be re-argued each time a caller
  changes. `zip` 9 returns an error for a name it cannot decode, which now refuses the archive, and
  it stops an entry that inflates past its declared size before our own budget does.
* **`rsa` 0.9 to 0.10** (the Marvin timing attack). It signs the Vertex token request. That code had
  no test, so one now signs with a generated key and verifies with its public half. Nothing here has
  sent such a token to Google with the new version.
* **`rsa` 0.9.10 is still in `Cargo.lock`**, as an optional dependency of `sqlx`'s MySQL driver. No
  target builds it. Recorded in `.cargo/audit.toml`.
* **SQLite before 3.54.0** (RUSTSEC-2026-0459) can answer a query with stale process memory when a
  database is opened beside a `-wal` of another page size. The fix needs `sqlx` 0.9, which needs
  Rust 1.94 (this workspace declares 1.90) and changes how built-up SQL strings are passed. Not
  done here. Instead the import, the one place a database from another program is opened, refuses
  such a pair. Recorded in `.cargo/audit.toml`.
* **`rustls` now marks its `ring` provider deprecated**, because it has no post-quantum key exchange.
  The local API keeps it, with the lint allowed at that one call and its test: it listens on this
  computer only, and the replacement provider needs a C toolchain in every build.

Still reported as warnings, which do not fail the check: 13 entries for unmaintained crates
(`chrono` is the only one this workspace names itself) and `glib` 0.18, which is Linux only.
`npm audit` still lists four low-severity entries through KaTeX; the offered fix downgrades the
editor.

`.github/workflows/advisories.yml` runs the release checklist's script every Monday. It has not run
on GitHub yet.

## 2026-12-13 — An undone summary edit is no longer saved, and a lost reply is read back (plan 1 T2)

Review finding X-5 of the 2026-12-13 whole-repository review: undoing a summary edit before the
800 ms autosave fired left the undone text queued, and it was saved. `SummaryPane`'s change handler
returned early when the editor matched the stored text, without replacing the queued patch. Plan 1
T2 (`docs/plans/2026-12-13-plan-1-fixes-outside-recording-r3.md`, untracked) also asked for the
latest value to win across a save in flight and a failed reply, without overwriting another
writer's change.

**The backend reply is what was committed.** `note_summary_update` committed the edit, then read
the summary again, so its reply could carry a later writer's revision. And `summary::state` read
the note and the revision in separate queries. Now:

* `summary::edit_and_state` reads the reply inside the edit's own transaction, before commit.
* `summary::state` runs its reads in one read transaction, through `state_in`.

The pane decides whether a write was its own from that pair: the attempted text at the pre-write
revision + 1.

**The pane writes the latest value, and judges every reply** (`lib/summarySave.ts`, one serial
lane through `useAutosave`):

* An edit that storage already holds, with no write in flight and the last outcome known, cancels
  what is queued and settles as Saved. That is the X-5 fix.
* A save always writes the editor's latest value, not the queued patch.
* A delivered revision conflict is a known outcome, and it never goes through a read-back (review
  finding X-R18). The draft stays, with "The summary changed elsewhere since your last save".
  Nothing is written until Retry save, which reads the summary again and saves the draft over it,
  or Discard, which now also puts the editor back to the stored text.
* Any other failure leaves the outcome unknown. The next save reads the summary back first. It
  settles if storage holds the latest text, and writes the latest text if storage holds the attempt
  or is untouched. Anything else is a conflict.
* Owner decision D4 (2026-12-13): after a lost reply, the attempted text at the next revision counts
  as this pane's own, even if another editor saved identical text at that moment.
* `useAutosave` gained an opt-in `onFailureWithNewerEdit`, so a lost reply with a newer edit queued
  goes on to the read-back instead of stopping. The other users of the hook are unchanged.
* A poll that began before an edit or a save, or that carries an older revision, is dropped.

**The editor's form of the stored text.** The editor serialises Markdown on load, and its first text
can differ from the stored text. That first text stands for the stored text: undoing back to it saves
nothing, and after a save it is written back as the exact stored text. This only holds while storage
still holds that text (review finding X-R21).

**Deviation: trailing whitespace counts as no change.** The plan said a value equal to the stored
text or to the editor's first text is unchanged. Measured in the browser check:

* For a stored `* one\n* two`, the editor's first text ends in a newline.
* After an edit, an undo comes back with an extra trailing blank line. The editor adds a trailing
  empty paragraph outside its undo history.
* Exact equality would save that blank line as a new revision.

Whitespace at the very end of the document renders as nothing, so it counts as no change. Lists keep
their `*` bullets in this editor. The plan's `* item` to `- item` was an example, not what happens.

**Tested:**

* `summary::tests`: `an_edit_replies_with_what_it_committed_while_another_writer_waits` and
  `a_summary_state_is_read_from_one_snapshot`.
  * The first uses the in-memory pool's single connection, first come first served, to put a waiting
    writer between the commit and a read made after it.
  * Against the old shape, an edit then a separate `state`, it fails: the reply reads `theirs` at
    revision 3.
  * A 200-round contention test, tried first, passed against the old shape too, and was dropped.
* `tests/summarySave.test.ts`: 25 cases, covering the decisions and the save sequences with held
  replies.
* `tools/visual-check/summary-undo.mjs`: 15 cases in headless Edge against the dev fixtures, with
  the debounce, the polls and every summary reply held by the check. Against the old pane and hook,
  the first case fails: the undone edit stays queued.
* The existing `summary-setup`, `transcript-topics`, `note-draft-navigation`,
  `note-changed-elsewhere` and `three-issues` pass.

**Not run, or waiting:**

* `summary-smoke.mjs` has the simple undo case for the real application, but it wasn't run. A run
  needs its own app build and a visible app with a global hotkey on the owner's desktop.
* The mounted-editor tests the plan puts in T10a (Vitest and jsdom) wait for that task: the
  normalisation no-op and the exact-text compensating write in a mounted `NoteEditor`.
* Native undo in the installed app is plan 1 T5's owner check.

## 2026-12-13 — Cloud captions are kept once per utterance when the whole pass fails (review X-3)

Plan 1, task T1 (`docs/plans/2026-12-13-plan-1-fixes-outside-recording-r3.md`, untracked). For
OpenAI, AssemblyAI and Deepgram meetings the note comes from the local whole-recording pass. When
that pass fails, `running_segments` saves the running transcript instead, and the readers had kept
every frame they forwarded. So a sentence was saved once per partial and once more as its final,
and OpenAI's deltas sat beside their completed text. The 2026-12-13 whole-repository review found
it (X-3).

* **Assembled at the reader, not at save time.** Each reader hands its frames to one
  `utterances::Utterances` store per session, keyed by the provider's own identity for the
  utterance. `finish` returns one entry per utterance: the final where there was one, otherwise
  the last text heard. Deduplicating in `running_segments` was rejected: by then the identity is
  gone, interleaved deltas can't be rebuilt, and the same words genuinely said twice would merge.
* **The identities.** OpenAI's `item_id` and `content_index`, AssemblyAI's `turn_order`, and
  Deepgram's channel plus segment `start` as a normalised finite number. Each is the provider's
  string, compared for equality. Keys are scoped by capture and socket generation, because an
  OpenAI rotation opens new sockets that may reuse item IDs. A key over 256 bytes counts as none.
  All three fields are read from documentation and fixtures. None has been checked against a live
  frame, including OpenAI's, whose live run on 2026-08-28 predates this.
* **Revisions.** OpenAI deltas are appended verbatim, whitespace included. AssemblyAI and Deepgram
  previews replace the text. A final sets text and speaker. A late partial after the final is
  ignored, a repeated final (AssemblyAI's formatted turn) replaces in place, and an empty final
  settles with the last text heard. An empty or whitespace frame never takes a slot, so silence
  consumes nothing, and an empty preview doesn't erase speech.
* **Frames with no identity.** Forwarded live as before. On a capture whose other frames carry
  identities they aren't kept: a replayed final and a second utterance with the same words can't
  be told apart (review X-R12). Each stretch of them that carried text counts as a gap.
* **A capture with no identities at all** keeps its finals in order, plus the text heard since
  the last one, and counts no gap for them (review X-R19, the in-scope option). Without that, a
  provider whose frames carry no recognised identity would end a meeting with no typed notes and
  no local engine as `NothingTranscribed`, which is what a quiet room gets. Failing such a meeting
  explicitly instead would change finalisation in `meeting.rs`, which belongs to plan 2. So that
  stricter outcome waits for plan 2.
* **Two budgets.** The live stream keeps `TranscriptBudget`: 16 MiB and 10,000 events, and
  admission before forwarding. It was cumulative until 2026-12-28 and now counts what waits to be
  shown. It no longer counts gaps; its refusals are counted for the debug line only. The retained
  store has its own ceilings, the same numbers. A slot costs one event plus its text, speaker and
  key bytes, and a revision refunds the old charge, so a long meeting of revisions no longer fills
  it. A refused revision changes nothing.
* **Gaps are unresolved losses, decided at `finish`.** A key's refused revision that nothing
  superseded (for OpenAI only a final supersedes a refused delta, because the missing words sit
  inside the text). A refused new key that never got a slot. An anonymous stretch on an identified
  capture. They count per capture stretch, so refusals on both captures at once are two. Up to 64
  refused new keys per capture are remembered, so a later final that fits resolves its own refusal
  (review X-R20). Past that bound, a stretch with a refusal that couldn't be remembered counts
  whether or not its final fitted later, so a cloud count can overstate. The meeting outcome's
  sentence in `labels.ts` now says the audio "may be missing" and names all three causes. The note
  text in `meeting/save.rs` still names two; that file is outside plan 1's scope.
* **Debug lines** at `finish`, under `KNEGISWHISPER_LOG=kw_meeting_core=debug`: one per keyed
  utterance (capture, revisions, final or unfinished, and the 1-based row it became, for T5's owner
  check, review X-R22), and one per capture (anonymous frames and how many had text, empty frames,
  live and retained refusals). No text, speaker or key is logged.

**Verified.** 37 new tests in `kw-meeting-core`. They drive the three production parsers and the
store through the same `Reader::receive` the sockets call, including: interleaved captures,
repeated words under two keys, whitespace deltas, late, duplicate and empty finals, unfinished
speech, a rotation reusing IDs, anonymous frames per provider, the all-anonymous capture, every
gap case with both X-R20 histories, exact byte and slot ceilings, contention between two threads,
and an undrained live receiver whose final still saves. Each parser also gets an identity test.
The source scan in `transcript_budget.rs` gave way to a behavioural test of admission before
forwarding, plus a scan that every reader goes through `Reader::receive`, takes a generation per
socket, and resets or clears the store. In the app, `select_transcript` with a failing whole pass
saves exactly the rows a reader finished with. The outcome label test checks the new sentence.
Not run: any live provider. T5 holds the owner's cloud-fallback check.

## 2026-12-11 — A dictation cut short at 30 minutes says so (KNEG-602)

A dictation keeps at most 30 minutes of audio (`MAX_RECORDING_SECONDS`). After that the microphone
stays open and the meter keeps moving, but the audio isn't kept. The first 30 minutes were
transcribed and typed as usual, and only the log said the rest was gone. KNEG-602 offered two
fixes: say so in the result and in history, or end the dictation at the cap. This takes the
first.

* **The result.** `Outcome::Inserted` carries `kept_minutes`, set only when the recording was
  cut. It is the capture's own length in whole minutes, so the number has one source, the cap in
  `audio-core`. Dictation's line, and Settings > Shortcuts, add: "Only the first 30 minutes were
  kept: a dictation holds no more, and what you said after that wasn't recorded." The line is not
  shown as an error.
* **The history row.** `record` writes a completed row with `error_code` `truncated`
  (`transcriptions::CUT_SHORT`) and `error_message` "Only the first 30 minutes were kept." There is
  no new column, so no migration. The row shows the message under its text, as a failed row shows
  its reason. Other codes on a completed row, which only imported rows have, still show nothing.
* **A failed dictation that was also cut** keeps its failure as its message. That it was cut is
  in the log only. One message per row, and the failure is the one to act on.
* **Every finish is reported, whatever ended it.** The Codex review found two gaps.
  * Finishing with a button sent no outcome event. Dictation's Stop and transcribe threw the
    returned outcome away, and the floating microphone kept only a failure. So a dictation cut
    short and finished by a button said so nowhere except in history.
    * `dictation_toggle` and `overlay_toggle` now report a finish through `report`, as a hotkey
      press does (`toggle_and_report`). The runtime's `toggle` had no other caller and is gone.
    * This also gives every button finish the line on Dictation and on Settings > Shortcuts. Before,
      only hotkey finishes had it.
    * The floating microphone now gets its failure banner from the event alone, not also from the
      command's error.
  * A hotkey finish while another page was open, or with the dashboard hidden in the tray, showed
    the notice nowhere in view.
    * `report` now tells the floating microphone too, as it already did of a failure. It sends
      `overlay-dictation-notice` with the minutes and never the text. The microphone shows the
      sentence in its banner, as a status with a grey dot, not an alert.
    * `overlay_message` decides what the microphone hears, and is tested.
  * The second review found the floating microphone cleared its last message only when its own
    button was pressed. So after a hotkey dictation, an old failure could hide the new notice, and
    an old notice could stay through an uncut dictation. Now a new recording, however it was
    started, clears both, and a cut-short notice replaces a stale error.
  * The same review found that a button finish now reloaded Dictation twice: once from the event,
    once from the button's own guard. The first answer was for the event to leave the reload to
    the guard while this page's button ran. The third review showed that could lose both: a
    setting changed on the page while transcribing supersedes the button's guard, which then skips
    its reload, and the new row stays out of the history. So the event reloads every time again.
    Two reads after a button finish are the cost, and the cheaper mistake.
* **Not covered:** a cut dictation with the floating microphone off, history off and Dictation not
  open says so nowhere. Nor does anything say so while recording, at the moment the cap is passed.
  Not run: a real 30-minute dictation, or whether each provider accepts a 30-minute upload, which
  KNEG-602 also left unchecked.

**Verified.** Tests in app-core (the outcome and the history entry carry 30 for a capture cut at
30 minutes), in the app (the row's code and message, and that a failed row keeps its reason), and
in the frontend (the line and the row). The new browser check `dictation-cut-short.mjs` uses a
fixture helper, `kw.dictationCutShort()`, to add the row `record` writes and send what `report`
sends. It confirms the line on Dictation, the newest history row, the floating microphone's notice
with no dictated text, and the floating microphone's messages across hotkey-started dictations:
4 of 4. The last part fails with the old floating-microphone code. This is against fixtures, not a 30-minute recording. Rust
reporting a button's finish isn't exercised there, since the fixtures don't model it.


## 2026-12-11 — Browser checks always mute Edge, and survive one slow Edge start (KNEG-594, KNEG-595)

* **Muted everywhere (KNEG-594).** `transcript-search.mjs` started Edge without `--mute-audio` and
  called the real `play()`, so a run could sound the fixture tone. Most checks that play passed
  the flag themselves. The Edge command line is now built by `edgeArgs` in `browser.mjs`, which
  always passes the flag, once, and the checks' own copies are gone. `launchPrivateEdge`, the
  design boards' Edge, is muted too. `browser.test.mjs` tests the command line without starting
  Edge, and CI runs it beside `run-all.test.mjs`.
* **One more start (KNEG-595).** Twice on 2026-12-08 the first check after the warm-up failed
  because Edge showed no page within 10 seconds, then passed alone. `launchEdge` now stops an
  Edge that misses the 10 seconds and starts it once more with 30. A second miss still fails. The
  cause of the slow start is not known. This hides one slow start; it doesn't explain it.
* The README no longer gives a count of the checks, which had gone stale at 42. `--list` shows
  them.

**Verified.**
* A probe holds Edge's debugging port with a stand-in server, so no page can be read. Never
  released, `launchEdge` fails at 41.8 s with the new message. Released after 11 s, the second
  start succeeds at 11.6 s. Either way, at most one Edge runs at a time and none is left after.
* The full run on this tree passed 45 of 46. `calendar-settings`, first after the warm-up, passed.
  That is one run, which can't show the retry is what saved it.
* `transcript-column` failed check 10 in dark. The recording's time stayed at 641 s through Find,
  where the check needs it to advance. Run alone, it passed. Its Edge has the same flags as before
  this change, since it already passed `--mute-audio`, so this reads as a timing flake. It is
  recorded here and not chased.
* **A stalled request can't hold a start (the Codex review).** The first version checked the
  deadline only between requests. An endpoint that accepted a request and never answered held
  `launchEdge` past both deadlines, with no retry and no cleanup.
  * The retry now lives in `startUntilPage`, which has no browser in it. Each poll gets a signal
    that aborts at the attempt's deadline, and is raced against it, so even a request that
    ignores the signal can't hold the attempt. `jsonAt` passes the signal to `fetch`.
  * Three tests with fakes: a stalled first attempt, then success; two stalled attempts, both
    stopped, then the message; and a page that comes up first time. Without the race, the two
    stall tests time out.
  * With real Edge and a stand-in server that accepts and never answers, never released fails at
    41.6 s with the message. Released at 11 s, the second start succeeds at 11.5 s. No Edge is
    left after either.


## 2026-12-11 — Six small backend fixes from the 2026-12-08 scans (KNEG-604, KNEG-614, KNEG-616, KNEG-593, KNEG-619, KNEG-622)

* **The OpenWhispr import checks emptiness inside its own transaction (KNEG-604).** The check ran
  before any lock, and the deferred transaction took the write lock only at its first insert. A
  folder or note written in between took a source row's id, and a source note could end up filed
  under a local folder. The import now begins `BEGIN IMMEDIATE` (sqlx's `begin_with`) and asks the
  empty check again on that connection (`ensure_empty_on`). Nothing else can write from the check
  to the commit. The early check stays, as a quick refusal before the source is opened. There is no
  test for the interleaving itself. The import tests pass.
* **A failed write of an import's outcome is logged (KNEG-614).** When route preparation failed or
  was cancelled, the stage write was `let _`, so a failed write left the row at "preparing" with
  nothing said. Both sites now log it with the job id.
* **Sidecar install hashes and unpacks off the async worker (KNEG-616).** Verifying and extracting
  run in `spawn_blocking`, in two steps so the progress callback still hears "Extracting". Promoting
  the files and sweeping the staging directory run there too. A blocking task that panics is
  reported as an I/O failure on the archive or staging path.
* **The meaning-search status counts the index once per pass, not once per batch (KNEG-593).**
  Counting reads and hashes every row of every note. A pass emits `semantic-changed` after each
  batch of 32 rows, and a download four times a second. Each event had Settings re-read the
  status, and so count again. While a pass or a download runs, the status now counts once and the
  pass adds what each batch stored, never past the total. When nothing is running, the next status
  counts afresh. The pass emits once more when it ends, so the screen shows that fresh count and
  not the running sum. The saving follows from that: one count per pass instead of one per batch.
  It is not timed. `run_batch` now returns how many rows it stored.
  * **The first count and the stores take turns.** The Codex review found a race in the first
    version. A count taken while a batch was being stored could already include that batch, which
    was then added twice, or miss it, which was then never added.
    * The second version kept a count only if no store overlapped it. The second review showed
      that was not enough: when counting takes longer than a batch, which is the large library
      this is for, every count overlaps a store. None was kept, and the library was recounted all
      pass long.
    * Now counting and storing each hold one gate. A count always sees a state between stores, and
      every store after it is added, using the rows `store` reports.
    * A store waits for at most one count, the first while a pass or download runs. After that the
      status reads what is kept and doesn't touch the gate.
    * A deterministic test holds the first count while a batch arrives. It checks the batch waits,
      is added once, and that three later statuses don't count again. With the store's gate
      removed, the test fails.
  * The pass does not count for itself. It runs at least once a minute, so a count at its start
    would cost something with Settings closed. Counting is still driven by someone looking.
* **Not changed here: replacing an installed sidecar can leave none.** The same review found that
  `promote` deletes the old install and then renames the new one onto it, and `remove_dir_all`
  can also stop partway. A failure at either point leaves no working install. This was there
  before. Fixing it needs a rollback that respects the rule against renaming a running install
  aside, so it is filed separately as KNEG-639.
* **Two wall-clock test limits are widened to what they prove (KNEG-619).** The redirect test's
  stalled client now holds for 5 s, not 300 ms, and the bound is 2.5 s, not 250 ms. That still
  proves the 50 ms deadline cut the read off rather than waiting it out. The third review found
  the client connected in a spawned task with no handshake. On a loaded runner the receiver could
  time out waiting for a connection and pass without testing a stalled read. The client now
  connects before the receiver starts, so its connection is already queued and the deadline can
  only be met on the read. It is held until the assertions are done. An outer 10 s timeout fails a
  receiver whose read has no deadline, where it would otherwise hang. The blocked-deletion test's bound is 2.5 s, not 1 s, well inside the 5 s busy timeout it
  asserts. Neither had failed.
* **Two text defects (KNEG-622).** `/// State changes.` moved from `pub mod finalisation` to
  `STATE_EVENT`, which it describes. A log message in `local_llm.rs` lost the run of spaces a missing
  line continuation had put inside it.


## 2026-12-11 — An edit made through the local API is no longer overwritten by autosave (KNEG-598)

The local API's PATCH and the app's autosave both replace a note's title and text unconditionally.
If someone typed in a note that an automation client had just edited, the app saved its older
copy and the API's edit was gone. The API had answered 200, and the app saved normally. An
outside review reproduced it on 2026-12-08.

**Decision: compare what the editor read, not a revision number.** The issue proposed a revision
on the note text that both writers check: a 409 from the API, and a reload prompt in the app. The
app half is done without a revision:

* Autosave sends the title and text it last read or saved.
* `notes::update_if_unchanged` writes only if the note still holds them. It answers `Updated`,
  `Missing` (gone, or in Trash) or `Changed`.
* `Changed` reaches the editor as a fixed sentence (`CHANGED_ELSEWHERE`), and the editor offers
  Reload note or Keep my version.

The comparison is the data itself:

* No migration and no wire change for the local API, MCP or CLI.
* `updated_at` could not serve: it is stored to the second, so two writes within a second would
  look the same.
* A title save is checked against the title only, so an API edit to the text doesn't hold up a
  rename.

**Not done: the API's 409.** An API client sends a whole replacement and holds no draft, so it has
nothing to guard. A client that wanted a guarded write would need a way to say what it read, which
the wire doesn't have. The app's side is where text was lost.

**Tested:**

* `notes-core`: a save from an old copy is refused and changes nothing; an unchanged save goes
  through and moves its base; a title save isn't held up by a text change; a note in Trash or gone
  is `Missing`.
* The command: refused with the sentence; then accepted from the stored copy; and an unguarded save
  as before.
* Browser check `note-changed-elsewhere.mjs`. On the code before this change, its first check
  fails, because the typed title replaced the API's. After it, all three checks pass: the conflict
  with both offers, Keep my version, and Reload note.

**After the Codex review:**

* Reload note drops the draft only once the stored version has been read. A read that fails used
  to leave the old editor on screen with the draft and both choices gone.
* A rename is no longer refused because the editor removed a legacy heading that repeats the title.
  Until something is saved, a body that differs from the stored one only by that is left out of
  the save. Before, Keep my version could then overwrite text the person never edited.
* Reload note reloads the library once, not twice.

Browser checks 4 and 5 cover the first two.

**After the second review:**

* Leaving the tidied body out of a rename broke a documented behaviour. The native notes-smoke
  expects a rename to save the body without the legacy heading. Now the rename goes on its own,
  guarded by the title. The tidied body follows as a separate write, guarded by the stored text,
  and is dropped quietly if that text was changed elsewhere.
* The editor that counts as the body "as it opened" is the first one only. *Start from transcript*
  builds a new editor around copied text, which is an edit. Before this, a rename made before
  autosave left that text unsaved.
* The expected values are bound by reference, not copied.

Browser checks 6 and 7 cover the first two. All seven checks pass.

**After the third and last review**, fixed without a fourth review, as the run allows:

* A successful rename is the new base at once, before the tidied body is tried. Tidying never
  fails the save. Before, a tidy write that failed made Retry report the editor's own rename as a
  change made elsewhere.
* Reload note does nothing if another note was opened while it read. Its two buttons are disabled
  while it reads. Before, a late answer could remount the previous note over the one now open.

The seven browser checks still pass. Neither of these two has a check of its own.

**Not verified:** the real local API against the running app.


## 2026-12-11 — The search popup says when search by meaning is off, or failed (KNEG-633, KNEG-634)

Two findings from the outside UX review of 2026-12-10.

**Failures read as nothing found (KNEG-633).** The title bar's search caught a failed
`searchByMeaning` and showed an empty list. If the words found nothing too, it said "No matching
notes". The backend already told the two cases apart: an empty answer while the feature is off or
its model is missing, and an error only when the search fails. So a rejection now puts "Closest in
meaning unavailable", with the reason, under the results, and the word results stay.

**Nothing pointed to the switch (KNEG-634).** Search by meaning is turned on only under Settings >
Local text models, next to the model it needs. That stays. The popup now reads `search.semantic`
once each time it opens, not on every keystroke, because the status read is the expensive one
(KNEG-593). While the setting is off, a line under the results opens that screen. It is a link, not
a second switch, so the settings audit's single writer holds. The fixtures' `settings_get` answers
`search.semantic` from their own meaning-search state, so the line matches what the fixtures
search.

**Measured** in headless Edge against dev fixtures (`meaning-search-notes.mjs`, three checks):

* off: the line shows and opens Local text models;
* on with `semantic_search` refused: the unavailable line with the reason, and the word results;
* on and answering: neither line.

The existing `meaning-search` check still passes.


## 2026-12-11 — Close says, once, that KnegisWhisper is still running in the tray (KNEG-629)

The title bar's Close is labelled "Close window". Pressing it hides the dashboard, which is
deliberate, because the hotkeys need the application running. But nothing on screen said so, and
the only Quit is in the tray menu. An outside UX review raised it on 2026-12-10.

**Decision.** Keep close-to-tray. The first time Close hides the dashboard, a native message says:
"KnegisWhisper is still running in the tray, so your shortcuts keep working. To quit, use Quit in
the tray menu." It is shown once. The internal key `tray.closeNoticeShown` records it. A flag that
can't be read counts as shown, so a broken settings table doesn't bring the message up on every
close. One that can't be written may show it again.

**Rejected:**

* Relabelling the button "Close to tray": the window's own Close is where people look for it.
* A setting to choose between close and quit: another decision, not needed to tell someone what
  happened.

**After the Codex review:** the question is claimed once a run, in process memory, before any work
is spawned. Two closes in quick succession can't both show the message, a later close in the same
run reads nothing, and a flag that can't be written shows it at most once more, on a later run.

**Tested,** against an in-memory database: shown on the first close only; a flag that can't be read
brings nothing up (the settings table dropped); a flag that can't be written still shows it this
once (triggers refuse the write). **Not verified:** the message in the real application. The fixtures have no native
dialogs, and the dashboard's Close is the window's.


## 2026-12-11 — Start at sign-in, which four documents said existed (KNEG-630)

`tauri-plugin-autostart` was registered in `lib.rs` from the first port, and nothing called it.
The application never started at sign-in, and couldn't show or remove an entry made some other
way. Four places said otherwise:

* the integration manifest (`platform:tray-autostart`, backend `crates/platform`, which has
  neither the tray nor autostart);
* the phase 1 line in `PHASES_0_6_COMPLETION_PLAN.md` ("all real");
* `ARCHITECTURE.md`'s crate layout;
* this log's own deviation note, true of the dependency only.

The parity gate didn't catch it, because `platform:` entries need no UI.

**Decision.**

* Two commands in `autostart.rs`: `autostart_get` reads the plugin's real state, and
  `autostart_set` changes it and reads it back.
* A switch on Settings > Shortcuts, "Start KnegisWhisper when you sign in", off until turned on.
* Shortcuts because the shortcuts are what need the application running. Settings has no general
  screen.
* The state is the operating system's, on Windows the `HKCU` Run key that Task Manager's Startup
  apps can also turn off. So it's read each time and never stored as a setting.

**A development build refuses to change it.** Turning it on there would register the development
executable. Turning it off would remove the installed application's entry, which has the same
name. Reading is harmless and allowed.

**Corrected in place:** `ARCHITECTURE.md`, the manifest entry (backend, UI and a note) and
`config/ui-surfaces.json`'s Shortcuts note. The phase 1 line is now true and stays as it is.

**After the Codex review:**

* The switch is read again whenever the dashboard regains focus. Closing the dashboard only hides
  it, so the screen can stay mounted while Task Manager turns the entry off.
* After a second review, the ordering lives in `lib/startAtSignIn.ts` and is tested with
  deferred promises. Only the latest read or change may set the switch. No read runs while a
  change is in flight, so a change's failure can't be hidden by one. A read that works clears a
  read that failed. A change that failed stays shown, and is labelled as a change.
* The text no longer promises that the app starts in the tray. A sign-in launch is the same as
  any other launch, and the dashboard opens. A start hidden in the tray would need a launch
  argument and is not built.

Seen in headless Edge against dev fixtures: the entry was changed behind the screen's back, the
switch showed the old state until the window got focus, and then showed the new one.

**Not verified:** a real sign-in, and the entry in an installed build. A development build can't
make one, by design. That check is for the owner.


## 2026-12-11 — What a failed save costs in the meeting window, and Stop recording anyway there (KNEG-592)

KNEG-587 guarded a page switch in the main window against losing a note edit whose save had
failed. The meeting window uses the same autosave, but its own ways out had not been examined:
Stop, the window closing, and the meeting ending while a save is failing.

**Read from the code:**

* `NotesDraft::update` stores the text in memory before it writes the crash copy (the sidecar). A
  failed disk write therefore still puts the latest text in the note that Stop saves, through
  `notes.take()`. Only the crash copy is behind.
* A save that never reached Rust, an IPC failure, leaves the edit only in the window.
* When the meeting ends, the window unmounts. The hook's cleanup tries one more save, which Rust
  refuses once no meeting is open, and then the edit is gone. That is the behaviour before
  KNEG-587.
* The window has no close button, but Alt+F4 isn't stopped for it. Destroying a webview doesn't
  unmount its React root, so a native close makes no last save at all. Only what Rust had already
  received is kept, while the meeting goes on recording. Stop on the Meetings page then gets no
  answer within five seconds and offers Stop recording anyway. The second Codex review corrected an
  earlier version of this line, which said a native close unmounts the page. Not tried natively.
  The fixtures can't close a window, and they don't measure whether the crash copy survives.

**Measured** in headless Edge against dev fixtures (`tools/visual-check/meeting-window-save.mjs`),
with `meeting_notes_update` refused:

* The edit stays on screen, with the failure and Retry save. This was already true.
* Before this change, the window's own Stop refused to stop and offered nothing else. The meeting
  window had no way to end a meeting while its notes couldn't save, unlike the Meetings page,
  which has offered **Stop recording anyway** since KNEG-418. Checks 2 to 4 failed.

**Decision.** The window's Stop offers **Stop recording anyway** after a failed save, with the
Meetings page's wording: the most recent edit may be missing. A Retry that succeeds takes the offer
away again. After the Codex review, a Stop that fails while the save is failing also shows its
error, which a condition had hidden in exactly that state. All five checks pass.

**Reviewed and kept.** After Stop recording anyway, the window's unmount still sends one more save.
Rust refuses it, because `NotesDraft::update` returns "No meeting is open" once Stop has taken the
draft. A new meeting can't open a draft before this one has finished. So the save can't write
anything, and suppressing it would only add a way for a stop that fails to lose the draft.

**Not changed, by decision:**

* The draft is still dropped when the meeting ends with a failed save. In the likely case, a disk
  failure, the note already has the text. The IPC case would need the window to hand its draft over
  after the meeting has gone.
* Stop pressed on the Meetings page asks the window over an event. The fixtures run each window as
  its own page, so that path is not measured here.


## 2026-12-11 — Three small changes from the UX review: the setup guide again, Never count by one press, and what Quit does while saving (KNEG-632, KNEG-635, KNEG-631)

**The setup guide can be opened again (KNEG-632).** Once closed or finished, and once any
dictation had worked, the guide never came back. "Show the setup guide" at the foot of the
Dictation task opens it for the visit and scrolls it into view: the page scrolls inside its own
pane, so scrolling the window, as the first version did, left the guide out of sight.
`GETTING_STARTED.md` no longer says Skip setup closes the guide for good. It does not clear `setup.guideDismissed`: clearing the flag
alone would not bring the guide back for anyone with a working dictation in history. Closing it
again writes the same answer it always did.

**Silencing a running meeting application with one press (KNEG-635).** Settings > Meetings
already listed each running meeting application with the program name the lists match. Each now
has **Never count** in its row. A press puts the name on the second list and off the first,
comparing without case as the matching does, and saves once through the lists' own guard.

* **No "Count as a meeting" there.** The first version had one. The Codex review showed it was
  wrong: every application in that list is already counted, either by a built-in detector or
  because it is already on the first list. For a built-in one like Teams, adding its name made
  it detected twice, and a dismissed offer for one identity let the other offer the same call
  again. Programs that aren't detected are added in the text box, as before.
* **Undoing a Never count** is done in the second text box, where the name stays. A blocked
  application drops out of the running list, and a one-press way back would need Rust to list
  blocked running applications too. That isn't built.
* **A list box left without a change saves nothing.** Pressing Never count takes the focus from
  a box, and that box's blur used to save and reload too. A blur now saves only when the lists
  differ from the last ones saved, and the save itself returns early when they are the same. The
  check counts one save and one reload. With the old blur it counted two reloads and failed.
* The review that raised this said there was no saved or error line. There was, and it is
  unchanged.

**What Quit does while a meeting is saved (KNEG-631, the small part).** The Meetings page now says,
under the progress: "Quit from the tray asks first: it can wait until the note is saved, or quit now
and keep the recording and your notes for Recover the next time KnegisWhisper opens." That is what
`quit.rs` asks.

**Not done: an estimate of how long saving takes.** The page doesn't reliably know the recording's
length once Stop has been pressed, and nothing in the app has measured each engine's and model's
speed, so an estimate would be invented. KNEG-392 is the measurement it would need. "Save now with
the live transcript" stays a separate design decision.

**Measured** in headless Edge against dev fixtures (`ux-review-items.mjs`, three checks, all pass):

* the guide's link opens it, and closing brings the link back;
* Never count saves the lists once, with the name on the second and off the first;
* the finishing view shows the Quit line.

Tested: `detectLists.ts`, for placing a name, case and blank lines.


## 2026-12-11 — The Notes library counts and lists every note, not only the newest hundred (KNEG-601)

The Notes page read the 100 most recently edited notes and built its folders, their counts and the
"not in a folder" list from those. A folder whose notes were all older read 0 and "No notes in this
folder.". Nothing said the list stopped. Found by an outside review on 2026-12-08.

**Decision.** Of the issue's options:

* Folders are counted in the database. A new `notes_counts` command, backed by
  `kw_notes_core::notes::counts`, groups the notes outside Trash by folder.
* A folder's notes are read when it is open and holds more than were loaded, up to 500. So are the
  notes in no folder, through a new `unfiled` filter on `notes_list_summaries`.
* The two reads merge into one list (`mergeNoteLists`), so dragging, opening and the rest of the
  page see the same notes the folder shows.
* Past 500, a line says how many are shown.
* A failed count is not a failed library: the folders then count what was loaded.

Rejected: paging the whole library, which is the issue's fourth option. It would change how the
library is navigated, which is a design question for later. Reading every folder at load wasn't
taken either: a closed folder needs only its count.

**Measured** in headless Edge against dev fixtures, with the library's own read cut to its newest
note (`notes-library-counts.mjs`). Before, all three checks fail: the counts, every open folder
listing all it holds, and the notes in no folder. After, all three pass.

**Tested:** `notes-core` counts across folders, the notes in none and Trash, and the unfiled list.
`noteGroups.ts` covers which groups need a read, the counts, and the merge.

**After the Codex review:**

* A note shown only by its folder's own read can be dragged. The drop handlers used the newest
  hundred alone.
* One failed group read no longer discards the others. Each stands alone, and one that fails says
  so with Retry.
* A save updates the cached group reads too (`acknowledgeInGroups`). Before, once a renamed note
  left the newest hundred, its old title came back from the cached read.

Checks 4 and 5 of the browser check cover the first two, and a unit test covers the third.

**After the second review:**

* A saved note now also joins its own folder's cached read. Without that, a note opened from
  search, beyond its folder's 500, vanished once it left the newest hundred.
* Group reads in flight are kept across folder toggles. They are tracked by revision and group,
  and an answer for a revision that has passed is dropped. Before, toggling any folder threw the
  answers away and read again.

**After the third and last review**, two small fixes were made without a fourth review, as the run
allows:

* A group's answer that arrives after a save has that save applied before it is kept. This reuses
  the acknowledgements the People list already reconciles.
* A save no longer copies the group lists it doesn't touch.

**Not verified:** a real library of more than a hundred notes in the application.


## 2026-12-11 — Late system audio is timed from the meeting's start in the live transcript (KNEG-591)

KNEG-586 fixed this for the recording on disk, not for the live transcript. An idle output device
delivers no system audio at all (KNEG-38). The local windowed provider timed each source's windows
by the samples that source had delivered. So in a meeting where nothing played for the first
minute, the far end's first words showed at 0:00, not at about 1:00. The same rows go into a note
whose whole-recording pass fails.

**Which clients have it.** Read in the code: only the local windowed provider. The OpenAI,
AssemblyAI and Deepgram clients and the local streaming client stamp each event with the time since
their session opened (`started.elapsed()`), so they are timed from the meeting's start already.

**Decision.** Place each source the way the recording does, without holding or sending silence:

* `kw_audio_core::LiveClock` applies `MixFeed::push_tick`'s rule to positions. A source that
  delivers nothing while the other does is silent for that stretch. When it delivers again, its
  block ends where the other's does. It reports a block's start only when that is later than where
  the source's own audio had reached.
* The pump runs every drain through it. When a source resumes later, it calls the new
  `MeetingTranscriptionProvider::source_resumes`.
* That method does nothing by default, so the cloud clients are untouched and nothing paid per
  second is sent.
* The local provider's version transcribes what the feed held from before the silence as a window
  of its own. It shows the words held back from that, then moves the feed's clock forward
  (`WindowFeed::resume_at`).

**Rejected.** Filling the gap with silence in the pump, which the issue raised. It would send silence
to providers that charge by the second. Even for the local provider it would make an hour of idle
loopback into an hour of samples to window. The speech finder would skip them, but they would be
held and counted all the same.

**Tested:**

* `LiveClock`: delivery every tick, a late start, a short first block, stop and start again, the
  microphone stalling, and a tick where neither delivers.
* A test that the live clock places every system block exactly where `MixFeed` puts it in the mix
  written to disk.
* `WindowFeed::resume_at`: a feed with nothing held, the tail returned, a tail too short to
  transcribe, and a feed already past the point.
* The local provider: late system audio is timed at 60 s; what was said before a quiet stretch keeps
  its own time; a source that wasn't behind is left alone.

Workspace tests: 2572 passed, 0 failed.

**Not verified:** a real meeting with nothing playing at first. That is still KNEG-596 and
`BENCH_CHECK.md` item 14.


## 2026-12-11 — One guard for backend event listeners, and the three that leaked (KNEG-608, KNEG-607)

Tauri's `listen` resolves after the effect that called it has returned. An effect whose cleanup
only calls the `unlisten` it was handed does nothing if it runs first, and the listener then stays
registered. The frontend guarded against this with a `disposed` flag written by hand in 22
effects. Three listeners had no guard: Shortcuts' hotkey and dictation-outcome listeners, and
Local text models' progress listener.

**Measured before and after**, in headless Edge against dev fixtures. Vite's dev server runs React
in StrictMode, which mounts every effect twice. The probe counted the mock's live event callbacks
(`__TAURI_INTERNALS__.callbacks.size`) after each of five visits to a screen and back to Dictation:

| | Shortcuts | Local text models | Transcription |
| --- | --- | --- | --- |
| before (baseline 6) | 7, 8, 9, 10, 11 | 12, 13, 14, 15, 16 | 16, 16, 16, 16, 16 |
| after (baseline 6) | 6, 6, 6, 6, 6 | 6, 6, 6, 6, 6 | 6, 6, 6, 6, 6 |

Before, each visit to either unguarded screen left one more listener behind. Transcription was
already guarded, and stayed flat. A release build leaks only if a screen closes within one IPC round
trip. In development it leaked on every visit.

**Decision.** `lib/tauriEvents.ts` has `listenUntilDisposed`, a plain function with no React,
tested with `node --test` like the rest of `src/lib`. `lib/useTauriEvent.ts` wraps it as a hook.
The hook subscribes once and reads the handler through `useLatest`, so a handler can use current
props and state without the listener being removed and added again. Six effects that only listen
now use it, 13 subscriptions in all:

* the three that leaked;
* Notes > Import's progress;
* Transcription's two;
* after the Codex review of the first commit, Settings > Meetings' one, Dictation's three and the
  Meetings page's four.

The tray's quit question in `SettingsDrafts.tsx` subscribes only inside Tauri, so it can't use the
hook. It returns `listenUntilDisposed` from its effect instead. Its old cleanup waited for the
subscription and then removed it, so a quit request that arrived in between was still answered.

Their "a ref, so a reload does not resubscribe" workarounds go with them. Before, Dictation's and
Meetings' listeners were removed and added again whenever `reload` changed.

**Not changed.** The other effects still write the flag by hand, in `App.tsx`, `Diagnostics.tsx`
and others. The same flag also guards those effects' other async reads, so it can't be taken out
with the listener. Those effects are correct. KNEG-607's hooks lint and its
`useAutosave` reducer tests are not part of this.


## 2026-12-10 — Meeting detection surveys outside the lifecycle lock (KNEG-613)

Every five seconds, `poll_for_meetings` took the lifecycle lock and, still holding it, ran
`meeting_detect::survey()` on a Tokio worker. The survey is synchronous. It reads the process
table, then enumerates every audio session on every capture device through COM.

**Measured first.** The issue said to time the survey before changing anything. A throwaway test,
not committed, ran it 20 times after a warm-up on this 8-core laptop, with 318 processes and
nothing capturing: 5.8 ms minimum, 6.1 ms median, 9.3 ms maximum. That is small here. It is still
synchronous work on an async worker under a lock that Start and Stop need, and it grows with
processes and capture devices.

**Decision.** Run the survey in `spawn_blocking` before taking the lock. Then take the lock, ask
`may_poll()` again in case a meeting started meanwhile, and decide and deliver the offer under it
as before. The lock's guarantee holds: no Start can slip between the decision and the window
operation. The decision now uses a reading a few milliseconds old. A quick `may_poll()` first
keeps a survey from starting while a meeting is already being recorded or finished.

One survey can still overlap a Start. That happens when the Start comes after the quick check, or
while the survey waits for a blocking thread. Its result is then discarded by the check under the
lock. That check compares the lifecycle's generation with the one seen before the survey, not only
the phase. A Start that failed, or a meeting started and already stopped, leaves the phase Idle
again. The second Codex review found that a phase-only check would have used the stale reading
then. The Codex review of this change suggested checking again inside the blocking task. It was
not done: that would need the async lock from a blocking thread, to save one survey of a few
milliseconds.

**Not measured:** a machine with meeting applications capturing, or a slower one.


## 2026-12-10 — The network boundary is enforced by Clippy (KNEG-609)

`NETWORK_BOUNDARY.md` said the boundary held "structurally, not by review", and the root
`Cargo.toml` said only `network-policy` depends on `reqwest`. Neither was checked by anything.
Nine crates and binaries depend on `reqwest`, and `kw_local_api::transport::client` builds a
second client.

**Decision.** A root `clippy.toml` lists reqwest's client constructors under
`disallowed-methods`. CI already runs Clippy with `-D warnings` on every target, so a new
client outside `network-policy` fails the Rust job. The exceptions carry
`#[allow(clippy::disallowed_methods)]` and a comment: the two in `network-policy` itself, the local
API's own client, and three test clients pointed at loopback stubs.

**Rejected.** An audit script under `tools/`, run in the Contracts job. It would have to parse Rust
to tell a construction from a mention. Clippy resolves paths, so a re-export or an alias can't
hide a construction from it.

**Measured with Clippy 1.99:**

* Before the exceptions were marked, Clippy failed on both `network-policy` sites.
* With them marked, `cargo +1.99.0 clippy --profile ci --workspace --all-targets -- -D warnings`
  passes.
* A deliberate `reqwest::Client::new()` in `kw-sidecar` failed it.
* `reqwest::Client::default()` and `ClientBuilder::default()` in the same probe passed. Adding
  them to `clippy.toml` produced "does not refer to a reachable function". This gap is written
  into `clippy.toml` and `NETWORK_BOUNDARY.md`. No code uses either today.

**The `Default` gap is accepted, not closed.** The Codex review of this change rated it P2.
Catching it would take a custom lint or an audit that parses Rust, because a grep finds only the
explicit forms and misses an inferred one, such as `#[derive(Default)]` on a struct holding a
`Client`. No code takes that route. The gap is written wherever the rule is described.

**Not changed.** Which crates depend on `reqwest`. They need it to name the request builder that
`NetworkPolicy` hands back.


## 2026-12-09 — The CPU sidecars get one thread per core, and what that was measured to buy

Another agent's speed review said no sidecar is ever told how many cores the machine has. Checked
against the `--help` of the sidecars installed on the owner's machine before anything changed:

| Sidecar | Its own default | What the app passed |
|---|---|---|
| `whisper-server` | `--threads 4` | nothing (`threads: None`) |
| `sherpa-onnx-offline` (Parakeet and the other transducers) | `--num-threads 2` | nothing |
| `sherpa-onnx-offline-speaker-diarization` | 1 thread for segmentation, 1 for embedding | nothing |
| `llama-server` | `-t -1`, chosen automatically | nothing |

The review was right about the first three and wrong about llama.cpp, which is left alone. Two
comments in the code said the sidecars' defaults were "better informed about the machine" than
this build; they are fixed numbers, and those comments are corrected.

**Decision.** `kw_sidecar::cpu::inference_threads()` gives one thread per physical core, from
`sysinfo` (already a dependency of `kw_sidecar`), at most 8. Without a physical count it takes half
the logical one; with neither, whisper's own 4. whisper-server and `sherpa-onnx-offline` get that
count. The diarizer gets it capped at `kw_meeting_core::diarization::USEFUL_THREADS`, 4.

**Alternatives rejected.**
- **Logical cores.** Whisper on 16 threads of this 8-core machine was slower than on 8.
- **No cap.** 8 is the largest count measured. Whether a bigger machine gains from more threads
  is unknown, so the count stops where the evidence does.
- **Diarization at 8.** It measured no faster than 4, and holds four more cores at the moment a
  meeting ends and the user is likely still working.

**Measurements.** The installed sidecars, started with the arguments the app's own builders
produce, with only the thread count varied. Audio is the repository fixture
`speech-16k-mono.wav` (6.33 s, one voice) repeated to 60 and 300 seconds, as
`PARAKEET_BENCHMARK.md` did. The machine is an AMD Ryzen AI 7 PRO 350: 8 cores, 16 threads,
23.6 GB. No app sidecar was running, but the machine was otherwise in use (28% load before the
first run); this was not a controlled lab. Wall time, in seconds:

| | 1 | 2 | 4 | 6 | 8 | 16 |
|---|---|---|---|---|---|---|
| whisper `ggml-base`, 60 s (mean of 3) | | | 5.65 | 4.21 | **3.75** | 4.37 |
| whisper `ggml-base`, 300 s (1 run) | | | 18.45 | | **15.16** | |
| Parakeet TDT 0.6B v3 int8, 60 s (mean of 2) | | 11.0 | 7.96 | | **6.59** | |
| Parakeet TDT 0.6B v3 int8, 300 s (1 run) | | 48.1 | 34.7 | | **31.0** | |
| Diarization, 300 s (1 run) | 35.2 | 23.1 | **17.8** | | 18.0 | |

Against each sidecar's old default, the new counts are:
- whisper: 1.51× faster on 60 s and 1.22× on 300 s;
- Parakeet: 1.67× and 1.55×;
- diarization: 1.98×.

At each length, every thread count returned the same output: the same transcript text (by
hash), and the same 95 diarization turns (by hash).

**Verified.**
- The speedups above, on these binaries and fixtures.
- The same output at every thread count, on this fixture.
- The arguments each builder produces, by unit test.
- The installed diarization CLI accepts the shipped arguments. This is `diarization_cli`'s
  ignored test, run against it with 4 threads.

**Not verified.**
- **The built application, end to end.** No dictation or meeting was run on a build with this
  change.
- **Multi-speaker audio.** Repeated single-voice audio is not natural speech. Whether a real
  multi-speaker meeting gets the same speaker turns at 4 threads as at 1 is not measured; ONNX
  Runtime can sum in a different order with more threads.
- **A live call.** Whisper now uses 8 cores while it transcribes. During a call this happens on
  dictation, or in the windowed live meeting mode. The `local-streaming` mode doesn't use whisper
  live; the owner's settings showed that mode in `BENCH_CHECK.md`'s 2026-09-26 entry. Whether that degrades the call is not measured.
- **Other models and machines.** Only whisper `base` was measured, not the larger models a
  meeting's whole-recording pass may use. Machines with more than 8 cores weren't tested.
- **Why whisper gained less on 300 s** (1.22×) than on 60 s (1.51×). That is one run.
  Sequential token decoding, which more threads don't speed up, would fit, but it isn't shown.

**Not changed.**
- `llama-server`, which already chooses automatically.
- The sherpa streaming server: `--num-work-threads=5`, real-time work.
- Known voices' embedding extraction, at `threads: 1` in `known_voices_native.rs`: small, and not
  measured.

The benchmark script and its raw results were scratch, not committed.


## 2026-12-09 — OpenAI's shut-down models leave the registry, and saved settings follow them

A note arrived, written outside this project, saying `main` (`992a5e2`, after #76) still offered
`gpt-5-mini` and `gpt-5-nano`, which OpenAI shuts down on Friday 2026-12-11. It was checked
before anything was changed. The note was right about the registry, about `build_body` sending
`reasoning_effort: "none"` only when the registry sets `supportsThinking`, and about cleanup's
raw-text fallback hiding a failed call. It missed three things:
- the replacements OpenAI names, `gpt-6.1-terra` and `gpt-6-luna`, are not the `gpt-5.6-terra`
  and `gpt-5.6-luna` already listed;
- `gpt-4.1-nano` had been shut down since 2026-10-23;
- nothing moved a saved model, so its smoke test would have failed against the current code.

The owner asked for the fix without a Linear issue.

**Where the change goes.** `config/provider-registry.json` is generated from the upstream
baseline, and the baseline is a record that must not be edited. So the change is a third
normalisation in `generate-provider-registry.mjs`. `RETIRED_REASONING_MODELS` withdraws a model
its provider shut down and puts the replacement in its place. The registry lists each pair under
`retiredModels`. The manifest keeps all ten ids, because the parity gate holds it to the
baseline, and its note says which three are withdrawn.

**Saved settings.** `reasoning::retire_saved_models` runs at startup, before summaries or cleanup
read their settings. It rewrites only `model`, and only for a cloud provider's own list: a
self-hosted URL and a company account are left alone. The other choice was to swap the id each
time a setting is read. That would have left the settings page showing an id the model menu no
longer has.

**Thinking.** Both new models declare `supportsThinking`, so cleanup and summaries send
`reasoning_effort: "none"`. Their OpenAI model pages list `none` among the efforts, with `medium`
as the default. Cleanup's token limit is sized for the text alone, so a model left at `medium`
could plausibly spend it all on reasoning and return nothing, which cleanup hides. That risk is
believed, not measured. The older `gpt-5.x` entries still declare no thinking; nothing about them
was checked here.

- *Documented, not tried.* No request has been sent to `gpt-6.1-terra` or `gpt-6-luna`. Whether
  the live API accepts `reasoning_effort: "none"`, `max_completion_tokens` and image input as the
  model pages say is unverified.
- *Not done by hand.* The note's smoke test: start the app with cleanup and summaries saved on
  `gpt-5-mini`, then check that the settings show GPT-6.1 Terra, that a deliberately messy
  dictation comes back changed, and that a summary comes back. Raw text in the editor is not
  evidence that cleanup ran.
- *Not reached by this.* A copy already installed keeps its own registry. After Friday, cleanup
  there types every dictation as transcribed until its user picks another model.
- *Next.* OpenAI shuts down `gpt-4.1` and `gpt-4.1-mini` on 2027-01-14 and names `gpt-6-luna` for
  both. Done on 2026-12-31.

Gates, run on the branch:
- the contract audits: parity, settings (and its 26 self-tests), binaries, commands, domains,
  registry `--check`, TypeScript types `--check`, features, capabilities;
- `fmt`, and Clippy on 1.99.0 and on 1.90, for the workspace and for `tauri-test`;
- workspace tests, 2,551 passed across 67 targets, and `tauri-test`, 710 passed;
- `tsc`, 655 frontend tests, the build and the bundle audit.

Not run: anything in the app.

## 2026-12-09 — Six findings from the 2026-12-08 reviews, fixed test-first in one branch

The owner chose six of the issues filed on 2026-12-08: KNEG-597, 599, 600, 603, 605 and 606, the
ones whose issue already named the fix. Each was implemented directly, not by Codex workers, on
`feat/batch-2026-12-09` from `ed31e14`. For each, the test was written first and seen to fail
for the reason the issue gave. Nothing had landed on `dev` since the issues were checked.

**Search said nothing was cut off (KNEG-600).** `notes::search_page` fetches one hit past the
limit, as `list_page` does since KNEG-588. Search keeps at most 200 hits whatever the API's
limit allows, so a request for 500 over 201 matches now says more remain.

**Exports dropped stored end times (KNEG-606).** A merged row ends where the latest of its parts
ends: a part's stored end when it is after its start, else its start. Only the last cue reads its
own end. It keeps the 3 s tail only when its last part has no stored end, since then nothing says
when the words stopped. Other cues still end where the next one starts.

**A failed write lost audio silently (KNEG-603).** `WavWriter` counts the samples it could not
write. Before the next write it cuts off any part of a failed block that landed, so a disk that
fills partway can't shift every later sample by a byte. The recorder keeps the first error.
The note's recording details and the Stop outcome say how much is missing. The note also says
when the transcript, made from the recording, is missing it too.

- *Not changed.* Recording goes on after a failed write, which since KNEG-736 is the decision
  (KNEG-626). Each second is tried again, so saving resumes by itself once the disk has room, and
  stopping would lose what could still be recorded. It doesn't keep the live transcript: a failed
  write ends the captions, because their times no longer match the file.
- *Not verified.* The partial write is tested through an injected write that lands three bytes.
  No disk was filled.

**Stop could leave a recording to be saved twice (KNEG-599).** The note saved at Stop is now
completed, and its recording attached, in one transaction, as Recover already did.

- *The trade.* An attachment that fails now rolls back the whole-recording transcript too. The
  meeting ends as failed, with Recover to finish the same note. Before, the transcript was kept
  in a note nothing linked to its recording, and Recover made a second note. Recover reruns the
  whole-recording pass, which takes minutes on a long meeting; a second note took the person's
  time instead. Chosen because the first is honest and the second is silent.
- A meeting saved with no note at Stop (a clean local stream, or a first save that failed) is
  created with its recording in one transaction too. When that fails, the note is saved alone,
  so a failed attachment never costs the note. That fallback, which needs a database error, is
  the one way left to get two notes: KNEG-625.

**Renamed speakers left summaries current (KNEG-605).** Migration 0023 keeps the note's speaker
names, as one JSON object, with each summary job and finished summary. A job takes them when it
starts, as KNEG-362 made it take the people, and generation uses those names. A result is
accepted only while they are still the note's. A finished summary is out of date when they
differ.

- *Why beside the hash, not in it.* Putting the names in `source_hash` would mark every existing
  summary of a note with names out of date the moment the database moved to 23. Summaries made
  before this keep no names (`NULL`) and are judged as before. A restored shared folder doesn't
  carry them either.
- *Checked.* `json_group_object(... ORDER BY speaker_id)` needs SQLite 3.44. The bundled one is
  newer, and a test that names, removes and restores a speaker shows the comparison is stable.

**Tray Quit skipped the main window (KNEG-597).** Every way out of Quit now first asks the main
window, on a handshake shaped like the meeting window's notes flush. The window settles its
drafts as a page switch does. A failed save answers `asking`; Quit brings the window forward and
waits for **Unsaved changes**. **Quit now** asks too: it was chosen about the meeting, not about
a note.

- *Deadlines.* The window has five seconds to answer at all, and no answer goes on with the exit:
  a window that can't answer can't save, and a Quit that never quits is the worse fault. Once it
  says it is asking there is no deadline, as the meeting questions have none.
- *Not run.* Pressing Quit in the application. The tests cover the window's answer over the real
  drafts registry and how Quit reads each reply, with the channel standing in for the events.

**Verified** on `ed155ac`:

- every contract audit and both generator checks, exit 0; four of the tool test files (72);
  `tsc`; the frontend tests (655); the build and the bundle audit; `fmt`;
- Clippy on 1.90 and on 1.99.0, for the whole workspace and for the app with `tauri-test`.
  1.99.0 found one thing, a six-field tuple in `summary::enqueue`, which is now a named row;
- the workspace tests, in the `ci` profile. The first run had one failure in 67 targets: the
  migration count test, which 0023 moves to 23. It passed after that. The app's `tauri-test`
  tests: 708 passed, 19 ignored;
- the browser checks `note-draft-navigation` and `settings-return`, for the drafts provider that
  now answers Quit. The other 40 were not run.

Not run: the licence notices, since no dependency changed. Nothing was tried in the application;
the by-hand checks are KNEG-624. Merged into `dev` as `e01f5da`.

---


## 2026-12-08 — Five findings from a Codex review, checked, then fixed by Codex workers

A Codex review filed KNEG-586 to KNEG-590. The owner asked for each to be checked against the code
first, and fixed by Codex workers if real. All five held on `a5f52f7`, as read in the code before
any brief was written. Four workers took one write surface each (run `20261208-review5`). Each
patch was reviewed and its tests rerun outside the sandbox before it was merged into `dev`.

**The microphone waited for system audio (KNEG-586).** `MixFeed::take` mixes only the samples
both streams have, and an idle WASAPI loopback delivers nothing (KNEG-38). So with system audio
on and nothing playing, every microphone sample stayed in memory until Stop. A crash left the
44-byte header, and sound that started later was mixed in from sample zero.
`MixFeed::push_tick` now takes one drain of each stream. A stream that delivered nothing while
the other did is silence for that drain. When it delivers again, its block ends where the
other's does. The recorder calls it on every drain.

- *The trade.* Alignment stays stream-relative, with the microphone as the clock. A loopback
  that *stalls* for a whole drain while playing is indistinguishable from an idle one, so its
  backlog lands a drain late for the rest of the meeting. Waiting a second drain before
  deciding would narrow that, at the cost of a second more lost to a crash. It was not done:
  the cpal capture thread is event-driven at about 10 ms, and a one-second stall is a guess,
  not a measurement. Recorded in `KNOWN_LIMITATIONS.md`.
- *Not changed.* The live pump still gets the raw per-source blocks. From the code, the local
  windowed pump times each source from its own samples, so after an idle start the live
  transcript's system-audio rows are early by the idle time. This is believed, not run: KNEG-591.
- *Not verified.* The tests use synthetic blocks only: 60 s recovered with
  `recover_interrupted`, a late start at a whole drain and at half a drain, the streams
  swapped, and equivalence with the old mixer when both deliver. The real case is
  `BENCH_CHECK.md` item 14.

**A failed note save was lost on a page switch (KNEG-587).** The guard every top-level
navigation goes through knew only Settings drafts. The note workspace now registers with it
(`useUnsavedWork`), so the existing dialog, retitled **Unsaved changes**, asks to save, discard
or stay. `useAutosave.settle` saves an edit still waiting on the debounce but never retries a
failed one by itself, because the registry settles before it discards.

- *Found in review, twice.* The first brief had `settle` normalise the title. The title field
  keeps the raw text and schedules the trimmed text, so a title with stray spaces re-scheduled
  a save, and **Discard changes** wrote. Removed in a repair round. The browser check, extended
  to that case, then caught a second path: `showModal` moves focus into the dialog, the title
  field's blur normalised it, and an autosave of the failed draft fired while the dialog was
  open. `normalizeTitle` now schedules only when nothing is pending, since the pending patch
  already holds the trimmed title. That was a third, narrower brief, because the one repair
  round had been used.
- *Evidence.* `note-draft-navigation.mjs` passes. On `a5f52f7` it passes both controls and
  fails at the first failed-save dialog. The worker's sandbox could not start the fixture
  server and Edge, so every browser run was the orchestrator's.
- *Not covered.* The meeting window's notes use the same autosave. Page switches do not
  unmount that window, and what a failed save costs there was not checked: KNEG-592.

**The largest API page hid the last record (KNEG-588).** The handlers asked storage for one row
more than the page, and storage clamps every request to 500, so at `limit=500` the probe came
back as 500. The probe moved into storage: `transcriptions::recent_page` and `notes::list_page`
clamp, fetch one more themselves, and say whether a row was cut off. `recent` and `list` keep
their signatures for the app's callers.

**Indexing reread the library for every batch (KNEG-589).** `pending` parsed every transcript
and loaded every stored hash to choose 32 rows. `PendingPass` walks notes in id order, sixteen
at a time with only their hashes, and parses each once per pass. The 2,048-row check parses 1,
64 or 2,048 transcripts, for one note of 2,048 rows, 64 of 32, or 2,048 of one. Before, it was
65, 4,160 or 133,120. Edits, deletions and Trash during a pass need no new rule: the stored
hash, `store`'s `EXISTS`, `search`'s filters and the next prune already cover them, and
`run_batch` keeps its generation check.

- *Not changed.* `counts` still reads every transcript whenever the status is read, and the
  Settings screen reads it after each batch while open: KNEG-593. Each wake also starts a pass
  from the first note, so an index that is already current is still read once per wake, as
  before.

**Meaning hits had no time (KNEG-590).** The indexer read a segment's `"start"`, but `Segment`
is saved as `"timestamp"`, and the test fixture wrote `"start"`, which hid it. Rows are now read
with `parse_stored` and timed by `transcript::row_starts_seconds`, which shares its conversion
with `row_start_seconds` and so with the Transcript tab. One behaviour changed: a transcript the
tab cannot open is no longer indexed, since a hit on it could not be opened either.

**Process.** luna/medium did KNEG-588, and sol/high did the rest. Only KNEG-587 needed more than
one round. The workers linted with the local default toolchain, 1.90. CI lints with the latest
stable, 1.99.0, and its `chunks_exact_to_as_chunks` failed a KNEG-586 test, so a fifth run
(luna) changed it to `as_chunks` in `761eae7`. That was 1.99.0's only finding in the four library
crates this run changed. Worker briefs now need to name `cargo +1.99.0 clippy`. Mid-run the owner
asked for a silent machine for two hours. That showed `transcript-search.mjs` launches Edge
without `--mute-audio` and calls the real `play()`, so a run can sound the fixture tone. Most of
the checks that play pass the flag themselves: KNEG-594.

**Verified on the merged tree** (`78992fc`; `e6c8da1` from 1.99.0 Clippy on). Claude Code
stopped the first gate run when the machine ran low on memory, and the rest ran once the owner
said to.

- every contract audit and both generator checks; the tool tests (209); `tsc`; the frontend tests
  (653); the build; `fmt`;
- Clippy on 1.90 and on 1.99.0, for the whole workspace and for the app with `tauri-test`;
- the workspace tests and the app's `tauri-test` tests (705, 19 ignored as before), all passing;
- the licence notices;
- 41 of the 42 browser checks in one run. `calendar-settings`, first in the run, failed because
  Edge did not start within 10 seconds, and passed alone. The same launch timeout hit the first
  check of an earlier run today: KNEG-595.

---


## 2026-12-05 — The owner's eight decisions, and the batch that needed none

The owner answered eight open design questions in one message and asked for the batch that needed
no decision to be built, each commit reviewed by one Codex session. This entry grows with the
batch; each part names its commit.

**A failed first try keeps the setup card (KNEG-329).** The card was pending while history was
empty, and a failed or cancelled dictation writes a row, so the person whose first try failed
lost the guide on their next visit. Pending is now "no dictation has worked": no completed row
with text, held in storage as `transcriptions::any_with_text`.

- *The trade.* An existing profile whose history holds only failures sees the card after this
  update. That is the case the decision is for, so it was kept.
- *Found by the review.* SQLite's one-argument `trim` strips spaces only, so a completed row of
  tabs or no-break spaces counted as text. Dictation decides "nothing heard" with Rust's
  `str::trim`; the query now lists the same characters, and a test builds the set from
  `char::is_whitespace` so the two cannot drift.
- *Verified.* Unit test in storage; an IPC test runs the command through a failed row, one that
  worked and a dismissal. *Not verified:* a failed first try in the application.

**Unfinished recordings always wait behind Review (KNEG-575).** The approved plan said one row
with Review; building it, one to three were listed open, and that departure was never put to
the owner. Asked, the owner chose the plan. `UNFINISHED_SHOWN_OPEN` became `UNFINISHED_PILLS`,
since its one remaining use is how many show as pills while a meeting has the page.

- *Verified.* A new browser check, `unfinished-review.mjs`, four checks at one and three
  recordings: all true, and all four false against the commit before. *Measured in headless
  Edge against dev fixtures, not in the Tauri window.*

**One wording (KNEG-577).** The owner took the three proposals: the note menu's Delete says Move
to Trash, which is what it does; "this computer" everywhere a person reads it; and one spelling.

- *Which spelling, and why.* British. The docs, the changelog and most of the interface already
  used it (cancelled, colour, labelled, organisation, normalise), and the US forms were a
  scattering: Minimize and Maximize on the title bar, recognize, summarize, finalized,
  initialize, labeled. Product names keep their own spelling (OpenAI Realtime).
- *Scope.* What a person reads: interface text, the messages Rust returns to it, and the two
  fixture mirrors of those messages. Comments, logs, probes, config notes and doc prose
  quoting history were left; `config/sidecars.json` still says "this machine" in descriptions
  no screen draws.
- *Left in KNEG-577:* the four save models, "Tidy up" against "Cleanup", the Copy buttons'
  shared name, date formats and type sizes.
- *Verified.* Frontend typecheck and 648 tests; the `tauri-test` lib run, 697; the four crates
  whose strings changed; workspace Clippy on 1.99.0; `trash.mjs` (now pressing Move to Trash)
  and `shell-title-bar.mjs` pass in headless Edge against dev fixtures.
- *Found by the review:* two more "this machine" phrases reach Diagnostics through system
  audio's reason, and the two native consent dialogs said "Authorize". Fixed in `a5e8c31`.

**Field edges and the live words (KNEG-511).** Both findings of the earlier design audit needed a
departure from the approved design, which is why they waited; the owner chose the departure.

- *Fields.* The design's fill alone is 1.15-1.3:1 against the ground, so a field at rest could
  not be found. Every field now carries `--field-ring`, a 1px inset edge in `--field-edge`:
  `#76767c` in dark (3.8:1 on `--panel`, 4.2:1 measured on the frame), `#858585` in light
  (3.5:1 measured on the frame). An inset shadow, not a border, so no field changes height, and
  focus keeps it under the lift it already had. This reverses the owner's ask of 2026-11-22 that
  Find in a transcript be a pill with no edge: the later, general decision was taken to cover
  it, and that is the one judgement here to look at again.
- *The live words.* Light `--dusk-text`'s warm ends were `#c4633f`, 4.0:1 on white and 3.7:1 on
  `--strip`, under 4.5:1 for 17px text. `#a34e2d` keeps the hue; the lowest point along the
  gradient is now 5.5:1 on the measured ground. Dark was 7.2:1 and is unchanged.
- *Verified.* A new browser check, `field-edges.mjs`: eight checks in light and dark, all true;
  against the commit before, seven false (the dark gradient was already fine). *Measured in
  headless Edge against dev fixtures, not in the Tauri window,* and only on the screens it
  visits; the meeting window's glass panel sits over the desktop and was not measured.
- *Found by the review of `f7eabd7`.* The library filter's and Find's inner inputs took the global
  input rule's ring as well as their box's, so each drew two. Their rules now clear it. The
  check had missed it: it skipped those inputs, visited neither Find nor the rename form, and
  would have taken a zero-width inset shadow as an edge. It now names the field styles each
  screen must measure (New folder's field, Find, Rename, a textarea among them), fails on an
  inner input with a ring, and accepts only an unblurred, unoffset ring at least 1px wide.
  Against `f7eabd7` it reads the two doubled rings, four checks false.

**What the pinned server says when it hears nothing (KNEG-576).** `cd6cb38` took `[BLANK_AUDIO]` out
of dictation and imports, tested against bodies written from whisper.cpp's source. The pinned
server (b4938, `ggml-base`) was now asked, with the shipped start arguments and decoder fields, for
3 s of silence, a 5 s 50 Hz hum, 10 s of faint noise, and a SAPI sentence followed by 12 s of
silence. Its eight answers are fixtures (`crates/transcription-core/tests/fixtures/whisper-server-b4938/`),
read by two unit tests through the same `interpret` the application uses.

- *Measured.* Silence and the hum give ` [BLANK_AUDIO]
`; in `verbose_json` one row whose words
  are five tokens (` [`, `BLANK`, `_`, `AUDIO`, `]`), and whose end can lie past the recording
  (10.0 s for 3 s). Faint noise gives nothing at all. The sentence then silence gave the sentence
  and no marker row. All six empty answers read as nothing heard; the sentence reads whole.
- *Believed, not measured.* Whether a larger model or real room tone puts a marker inside a row
  with words; the hand-written test for that case stays. The import path was not run in the
  application here.

**Measured in the application, off the owner's data (KNEG-571, 573, 574, 538, 569, 564, 558).** A
release build with `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` is optimised and `panic=abort`, serves the
embedded frontend from `http://tauri.localhost/`, and still honours `KW_AUTOMATION_PROFILE`. It was started
on fresh profiles under `target/native/`, given an access list of the user, SYSTEM and Administrators only:
a folder that inherits more is refused at startup by the private-folder check, as the first attempt found.
Screens were read over CDP on port 9337 (the main window is the target with no `#` in its address).

- *KNEG-571.* Shortcuts draws one card, Dictation (fixtures draw three); its intro still promised "the other
  actions" and now says only what is there. Providers lists "Your own server" alone under custom endpoints and
  no company accounts. A key stored for the dead `translation-custom` slot showed as "Translation, Key saved"
  after a reload, and a synthetic AWS Bedrock company account made "company accounts" appear on Providers and
  on Cleanup & summaries. Neither credential is real; the profile's store is in memory.
- *KNEG-573.* With the real registry: speech models, 1 recommended and "All models (14 more)" closed; text
  models, 6 recommended and "All models (29 more)" closed, family headings inside.
- *KNEG-574.* Diagnostics' meeting detection read the microphone watcher over 1 capture device, the meeting
  window hidden from capture by read-back, and no meeting application running. Meeting settings no longer
  carries either mechanism line, and Known voices is not drawn.
- *KNEG-538.* A synthetic note with two unnamed speakers, `speaker_0` named Anna through
  `note_speaker_rename`: the index then held Anna on her two lines. The title bar found "anna budget" and
  "anna friday" on her lines, nothing for "anna another" (the other speaker said it), and the note for
  "budget".
- *KNEG-569.* The b4938 server and `ggml-base` copied into the profile; `local_server_start` ran it as the
  app's child, in a job by `IsProcessInJob`. The app was ended with no cleanup; the server was gone 266 ms
  later.
- *KNEG-564, the lock.* A second copy on the same profile exited with code 0 and the log line "another copy
  of KnegisWhisper is using this data folder"; the first kept running.
- *KNEG-564, the plugin.* A throwaway profile skips the single-instance plugin, so a scratch build, never
  committed, forced `shows_the_running_copy` to true. The first copy's main window was closed to the tray
  through its own close (`WM_CLOSE`), then a second copy was started on another profile: it exited with code
  0, and the first copy logged "a second copy was started; showing this one" with its main window visible,
  not minimised and in the foreground. A first try hid the window with a raw `ShowWindow(SW_HIDE)` behind
  the window library's back; the window then took the foreground but stayed hidden, because the library
  still counted it visible. That was the method, not the application.
- *KNEG-558, in passing.* The build ran its automatic update check at startup and Diagnostics read "Up to
  date. You have v0.2.0, the newest published release": the app's own request, not curl.

**Search by a remembered voice's name (KNEG-538, part 2).** Part 1, names given to speakers, landed
earlier (migration 0019) and was measured in the application today. Part 2 asked that a person
remembered once be found in later meetings without being named in each. Read from the code: when
Known voices recognises a speaker, the note save writes the voice's name into that note's
`speaker_mappings` row (`known_voices::persist`, origin `automatic`), and part 1's insert trigger on
`speaker_mappings` re-indexes the note's rows with it. So no search code was needed, and the claim is
now tested rather than believed: `a_voice_remembered_once_is_found_by_name_in_a_later_meeting` saves
a meeting through the same save that runs Known voices, with the switch set in the test. "ada budget"
finds the remembered speaker's line, and not the unrecognised speaker's words. After the voice is
renamed, earlier notes keep the name they show, as the Transcript tab does, and a meeting saved
afterwards carries the new name. A name typed in a note wins. With the mapping trigger dropped, the
test fails (0 hits). *Not verified:* any of it with real voices. Known voices cannot be switched on in
this build until its matching is validated on labelled recordings (KNEG-319); that is 319's, not this
issue's.

**Search by meaning (KNEG-73).** The owner chose to build it rather than decline it. The deferral named
a Qdrant sidecar, MiniLM and ONNX Runtime; none of the three was used.

- *The model.* Measured before building, against the llama.cpp server already pinned (b9763) in
  embedding mode: ggml-org's BGE-M3 Q8_0 (BAAI, MIT, 635 MB; ggml-org are the llama.cpp maintainers),
  pinned to commit `9eba04c5` with the digest measured by hashing the download, which agreed with
  the LFS digest Hugging Face states. EmbeddingGemma (Gemma terms) and Nomic Embed v2 (Apache-2.0)
  were the alternatives; BGE-M3 is the cleanest licence and needs no query prefix. Eight English and
  Swedish questions against seven rows: the wanted row first five times and in the top two every
  time; unrelated rows scored 0.40-0.50, wanted rows 0.41-0.76. CLS pooling is the model's default
  (forcing it changed nothing). Seven rows embedded in 0.13-0.20 s on this CPU.
- *The index.* `note_row_vectors` (migration 0022): one vector per transcript row, with the model id
  and a SHA-256 of the row's text, never the text, so the index is no second copy of a transcript.
  A row whose text changes is pending again; a hit whose text no longer matches its vector is not
  returned; notes in Trash are neither indexed nor found; a deleted note's vectors cascade; another
  model's vectors are pruned. Ranking is brute-force cosine (`kw_notes_core::semantic`), at most two
  rows from one note, over a floor of 0.42 set from the measurement above.
- *The runtime.* `semantic.rs`: a second llama.cpp server, embedding only, one slot, on its own
  loopback port with a per-start key, reached through `ManagedPeer` like the text server, stopped
  after five idle minutes. A worker embeds pending rows 32 at a time while the switch is on and the
  model is there, woken by the switch and otherwise every minute. Rows are embedded from their first
  2000 characters. `kw-network-policy` gains `loopback_post`, so the app still names no `reqwest`.
- *The screen.* Settings > Local text models gains "search by meaning": Install (635 MB, through the
  same verified download as text models, and the llama.cpp server if it is missing), the switch,
  "Lines read", Remove (asks first; deletes the model and the index, never notes). The title bar asks
  for meaning beside the words and lists "Closest in meaning" after them, leaving out a line the words
  already point at; its failure shows nothing extra rather than an error.
- *Contracts.* `search.semantic` registered; `search:semantic` is `replaced-with-local-equivalent`
  with a dated note; `tools/model-pin --verify-stated` covers the model's own pin file (run live: it
  matches at its commit).
- *Measured in the application.* A release build with debug assertions on a private throwaway
  profile, the llama.cpp server and the model copied in, three synthetic notes (seven lines, English
  and Swedish). Turned on over IPC: all seven lines read in 3.1 s including the server's start; the
  server ran as the app's child with `--embedding` on 127.0.0.1. The index table holds ids, the
  model, a hash and a 4096-byte vector per line, and no text column. Six questions typed into the
  title bar: the line meant came first for four ("vem ansvarar för översättningen", "is the pilot
  funded", "när är nästa möte", "kitchen equipment"); "when do we ship" put the hiring line above the
  release line, as the pre-build measurement had, and "who is responsible for translations" put the
  release line, which also names the localisation pass, above Anna's. At most two lines came from one
  note. Turned off: search returned nothing and the server was gone. *Not measured:* a real library;
  the floor of 0.42 lets weakly related lines into a short list, which reads as a ranked list should.
- *Review (Codex, 95f6dae).* Three findings, all confirmed. **P2:** turning it off or pressing Remove
  did not stop a batch already in flight: the worker read the switch once per batch, so a batch
  could start the server after the switch-off had stopped it, and a batch embedded before Remove
  could store its vectors after Remove had cleared the index (`store` checked only that the note
  existed). Fixed with one gate, a generation in the database (`semantic_index`, in migration 0022,
  which no build has shipped): turning off moves it on, and clearing moves it on in the same
  transaction as the delete; a batch reads it before reading the switch, a server start is refused
  under the server's lock if it moved, and every insert checks it in its own statement, so the check
  and the write cannot be split. Remove now clears before it stops the server. A run cut short by
  the switch is no longer reported as an indexing failure. Test: a batch that finishes after a clear
  or a switch-off stores nothing. Measured in the application afterwards, the same kind of build
  and profile with a fourth synthetic note of 1,500 lines so indexing ran for a while: Remove
  pressed at 320 of 1,507 lines left no vectors, the generation at 1, no server and no model file,
  and still no vectors four seconds later; the switch turned off at 320 left 320 four seconds later
  and no error, and turned on again it read all 1,507 and answered a question. Indexing was running
  at both presses; whether a batch was mid-request at that instant is not observable from outside.
  **P3:** each downloaded chunk announced progress and each
  announcement re-read the whole status, hashing every line; progress is now announced at most
  four times a second and the screen merges overlapping reads. **P3:** BUILD_PLAN still called it
  deferred in four places; corrected in place.
- *Review (Codex, e01b96b).* Three more, all confirmed. A cancelled step was recognised by the switch
  as it stood at the end, so an old batch that failed after the switch went off and on again showed
  as an indexing error, and a search whose embedding finished before a switch-off still returned its
  hits after it. A step is now judged by the generation it began under (`still_current`, tested):
  moved means cancelled, however the step ended. And one sentence under BUILD_PLAN's chunk I heading
  still said half was built.
- *Review (Codex, 29ae31a).* One more, confirmed: only the embedding was judged that way, so a
  database error in `pending` or `store`, such as a lock met while a teardown wrote (the reviewer
  reproduced one with the exact insert), still showed as an indexing failure. Each batch as a whole,
  the prune before them, and a search from its embedding to its hits now run through `judged`, which
  awaits the step and then reads the generation.
- *Review (Codex, f5dd3af).* The code met the requirements; the test did not: it handed `judged` a
  made-up error, so putting `pending` or `store` back outside the guard would have passed it. The
  batch is now `run_batch` (pending, embed, store, judged), with the embedder passed in, and the
  test fails a real step: the embedder drops the vectors table, so `store` meets SQLite's own "no
  such table". Without a switch-off the error is reported; switched off and on again during the
  embedding, the batch is cancelled; and with the guard taken out, the test fails on that error. The
  review of that commit (`23531fa`) found nothing. The application check was repeated at it, fresh
  profile database, same notes: switched off at 320 of 1,507 lines, still 320 and no error four
  seconds later and no hits while off; on again, 800 read with no error and the pilot note first for
  "is the pilot funded"; Remove then left no vectors, generation 2, no server, no error.

**Transcript sections named by topic (KNEG-449).** The owner approved the design as one bundle: an
optional field, a new column, and an edited summary falling back to time blocks. Read from the code
first; every point the issue raised held.

- *The protocol.* `Summary` gains `topics: [{title, start}]`, optional with `serde(default)` and
  skipped when empty, so a response or a step saved in `chunks_json` before this still reads (the
  type keeps `deny_unknown_fields`). The prompt asks for at most twelve, titles of at most six words,
  each starting on a cited row. A bad topic is dropped, not fatal: topics only name sections, and a
  summary that is right about decisions should not fail over a misplaced heading.
- *Combining.* The combine step's model sees only the rows the pair cites, which need not include
  where a subject starts. So the code joins the parts' topics (`merge_topics`): parts are in order,
  and a subject named the same on both sides of a boundary keeps the earlier start. The model's own
  topics from a combine are ignored.
- *Storage.* Migration 0021 adds `topics_json` (title and row index, as `references_json` resolves
  citations), written by `finish`, which now records `prompt_version` 3. A database at 21 is refused
  by every older build, as 20 already was. Shared-folder packages read `references_json` strictly and
  were left alone, so a recipient sees time blocks.
- *The column.* `summaryTopics` lends topics only from a summary a model made, not edited, not out of
  date and not legacy; `transcriptSections` uses them only if every topic starts on a row the
  transcript has, in strictly increasing order, and otherwise keeps time blocks. Rows before the first
  topic join it. NoteWorkspace reads the summary state itself and again on `note-summary-changed`.
- *Verified.* Unit tests in `reasoning-core` (old shape reads, bad topics dropped, parts joined), in
  `notes-core` (stored, replaced, `prompt_version` 3) and three in the frontend; `transcript-topics.mjs`,
  four checks in headless Edge against dev fixtures (the fourth added with the review's stale-summary
  fix), the second false against the commit before.
  *Not verified:* a real model asked for topics. Whether models give sensible titles and starts is
  believed from the prompt, not measured; nothing ran a summary end to end with this prompt.
- *Found by the review of `ed3daa8`.* Three things, all fixed. Merged topics went back into the next
  combine step's input, so a long meeting's later layers could exceed the budget the size limit
  protects (a synthetic four-extract case did); combine inputs and the size limit now leave topics
  out. A topic of the wrong shape (no title, a null, an extra field)
  failed the whole summary at deserialisation, before it could be dropped; topics are now read one
  by one and a bad one is dropped. And the column re-read the summary only when the note opened or
  the summary changed, but the people and the transcript are part of its freshness, so adding a
  person left topic headings over an out-of-date summary; it re-reads when either changes.
- *Found by the review of `ea4f6f0`.* Three more, all fixed in `b14bda2`. serde's derived `Topic`
  also accepted a positional array, so `["Heading","s0"]` passed for a topic; only objects are read
  now. The test of the topic-free combine input exercised a helper the worker did not call; the
  worker now builds the input with `combine_input` and sizes each step with `Summary::bounded_size`,
  and the test asserts both leave topics out and encode exactly as a summary without them. And the
  helper cloned every summary to serialise it; a borrowed view does it without the copy. The review
  of `b14bda2` found nothing.

**Take notes from the Meetings page (KNEG-369).** The issue named two designs: an action that opens
the meeting window's editor, or a second editor in the main window sharing one draft, which needs an
ownership or merge rule across windows and a flush covering both. The owner asked for it to be built;
the smaller was chosen, because it meets the issue's own evaluation (note-taking found from the main
window, a draft left and returned to, the last edit kept at Stop, which the meeting window already
does) without a second writer to one draft.

- *What it is.* A new command, `meeting_notes_focus`, refused unless a meeting is being recorded
  (`notes_can_open`: Recording, RecordingWithoutTranscript or Stalled; not while it finishes). It shows
  the window in Panel mode only if it is hidden, so a moved panel stays put, makes it activatable as
  Start does, focuses it, and delivers `meeting-notes-focus`. The panel selects My notes and focuses
  the editor, or, when the notes are covered for a screen share, the button that uncovers them; it
  never uncovers them itself.
- *Verified.* A unit test of the state rule; `meeting-take-notes.mjs`, four checks in headless Edge
  against dev fixtures, three false against the commit before. *Not verified:* the window coming
  forward and taking focus in the real application; that is Rust's `set_focus`, and Windows may
  refuse a focus change to a background process, which a person would see as a flashing taskbar
  button.
- *Found by the review of `456436e`.* A request made while the notes were still loading, or the
  editor still being built, was tried once and lost. It now waits until the editor reports ready
  (NoteEditor's `onReady`), and check 5 holds the notes back to prove it. Take notes also went
  through the page's mutation guard, which reloads eight settings after any action; it reports a
  refusal without that reload now, since focusing a window changes nothing the page shows.
- *Found by the full browser suite at the end of the batch.* `meeting-discard.mjs` check 3 asserted
  the live view's buttons as exactly Discard and Stop and save, so Take notes made it false; the runs
  while building this checked only the new check and `meeting-plan`. The expectation now includes
  Take notes. The suite at `966f645` was 40 of 41; with this, the three meeting checks pass. Its
  review found the same check promised the Discarded caveat would be gone after a new Start but
  tested the other caveat (the unconfirmed-notes warning); it now tests both.

**The browser checks get a workflow (KNEG-579).** The owner chose to spend Actions minutes on them.
`.github/workflows/visual-checks.yml` runs `run-all.mjs` on `windows-latest`, weekly (Wednesday 05:00
UTC, two days off the pin check) and on dispatch, with an optional `only` list, and uploads
`target/visual-check/` whatever the result.

- *Why weekly and not per pull request.* One full pass took about 18 minutes locally; a hosted runner
  is slower and Windows minutes count double. Weekly catches a check going stale, which is how two
  went unnoticed for weeks, without paying on every change.
- *Not verified.* It has not run: proving it needs a push and a dispatch, and neither was asked
  for. That the runner image's Edge is found by `findEdge` and behaves as the local one does in the
  timing-sensitive checks is believed. The YAML parses; `actionlint` is not installed here.

**A startup failure names each cause once (KNEG-570).** `setup` wrapped the database step's error with
`anyhow!("could not open the database: {error:#}")`. `{:#}` joins every cause of a chain into the one line,
and `startup_failure::message` then has no causes left to deduplicate, so "unable to open database file"
appeared three times: once from `StorageError`, once from `sqlx`, once from SQLite. The step now attaches
"could not open the database" as context (`state::open_database`) and keeps the error as its cause, which
the message lists once. A test opens a directory where the database should be, the failure checked by hand
on 2026-11-24, and counts the phrase: three with the old formatting, one now.

- *Found by the review of `a5eecd8`.* Two things. On Unix the private-file check refuses a directory
  before SQLite sees it, so the phrase would never appear and the test would fail there; it now
  counts the error's root cause, whatever it is, and checks the SQLite phrase on Windows only. And
  the other steps of `AppState::open` (the private folders on Unix, the network policy) had lost
  the outer "could not open the database" that the old wrapper gave every failure, wrongly for
  them. Each now names itself as its failure's context. *Not run:* the Unix branch; it is read
  from `prepare_sqlite`.
- *Measured in an optimised build.* A release build with `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`
  (optimised, `panic=abort`, and so honouring `KW_AUTOMATION_PROFILE`), started on a private
  throwaway profile with a directory where the database goes: a box titled KnegisWhisper read "could
  not open the database" and "database error: error returned from database: (code: 526) unable to
  open database file", each once; the log had the same; the process exited with code 1 once the box
  was closed. Read through UI Automation, closed with `WM_CLOSE`. A shipped release ignores the
  throwaway profile, so this is as close as a check off the owner's data can get.
- *Seen on the way, fixed.* The box showed the log path with Windows' `\\?\` long-path prefix, which
  nobody types; `startup_failure` now drops it. A first run on a profile folder that inherited wide
  permissions stopped earlier, with the private-folder check's own reason, which still said "this
  machine's administrators"; the two access-list sentences say "this computer's" now (KNEG-577).

**What a read-only import writes to the source's `-shm` (KNEG-507).** The importer's doc said
SQLite "may update" the `-shm` beside a WAL source; that was believed, and the wording was changed
around it rather than traced. Measured with a WAL source held open by a writer and a row only in
the WAL: one import changed one byte of the 32 KiB `-shm`, offset 104, from 0 to 2. That is
`aReadMark[1]` in SQLite's `WalCkptInfo`, set to the WAL's two frames: a reader mark and nothing
else. A new test allows changes only in the five four-byte reader marks (100..120; the review of
`2323bf6` found the first version allowed the whole 40-byte checkpoint block, lock bytes and
backfill counter included); the main file and the WAL were already held byte for byte. *Not measured:* a real OpenWhispr `transcriptions.db`,
which needs the owner's go-ahead to read.

**Crepe's other icons (KNEG-521's remainder).** `e24d45d` fixed the editor's Add and Drag handles
and recorded the belief that Crepe's other controls shared their 1:1 icons. Measured: the
toolbar over marked text drew its icons at 1.22:1 at rest and 1.04:1 pointed at in light (1.36
and 1.02 in dark). The toolbar, the link preview and editor, a table's cell and line handles and
the image block now take the handle's colours (the text at 50%, the hover `--wash`) in their own
scopes; the editor's own variables stay, because a table's grid lines and the marked-text grey
read them. Now 3.94:1 and 3.86:1 in light, 4.85:1 and 4.6:1 in dark.

- *Found by the review of `490fd0a`.* Marked text in the editor read `--crepe-color-hover`, so an
  image caption, an image's link field and a link's address, inside the newly scoped controls,
  would have marked text in the paler `--wash`. The selection now reads `--kw-editor-mark`,
  resolved once at the editor's root, so no control's hover colour reaches it. Check 11 now
  compares those three selections with a paragraph's: false against `490fd0a`, true now.
- *Found by the review of `f81c4d7`.* The link editor is not inside `.ProseMirror`: Milkdown's
  tooltip provider appends it to the editor's parent. Its address field never had the editor's
  marked-text grey, before this work or after, and check 11 hid that by building it inside. The
  selection rule now names `.milkdown-link-edit` too, and the check builds it where Milkdown does.
- *Verified.* `editor-handles.mjs` gains checks 9 to 11, all true, and false against the commit
  before. The toolbar is measured as drawn; the link tooltip, table handles and image block are
  measured by the variables in their scope, not as drawn, because the fixtures' notes have no
  link, table or image.

## 2026-12-04 — The hidden list panel takes no focus, and the fixtures have a provider with no key again

Two small items the census of 2026-12-03 left behind (KNEG-581, KNEG-580).

**The panel.** The Notes list panel slides shut over 0.4s and was invisible only at the end of
it, so for 0.4s a hidden panel's buttons could take focus and then drop it to the page.
`400530c` repaired that for Share folder alone, in the dialog. It is now repaired where the
panel is drawn (`SplitView`): a collapsed panel is `inert` at once, and focus the collapse
would strand goes to the Show list button.

- *Why `inert` alone was not enough.* It stops the panel taking focus, which turns "focus is
  dropped after 0.4s" into "focus is dropped at once". The two ways focus is stranded each
  need the move: focus is in the panel as it collapses; or focus left the panel for a dialog,
  the panel collapsed behind it, and the dialog closes with nowhere to hand focus back.
- *The second case was not what KNEG-581 believed.* It believed a confirmation's opener was a
  button in the panel that would take focus and lose it 0.4s later. Measured on the commit
  before the change: 60 ms after Delete folder's question closed, focus was already on the
  page. The question is asked from the folder menu, which is drawn outside the panel and is
  gone by then. So `SplitView` remembers whether focus was last in the panel, and counts a
  dialog or a menu opened from it as still there.
- *What it does not change.* With the panel open, a cancelled question from a menu leaves
  focus wherever it left it before. That was not measured: the one-off probe for it did not
  start. `FolderSharing`'s own repair is left in place; it now does the same thing twice.

**A review of `c2f4d3f` found two things, both true (the same day).** A second reviewer read
the commit; it could not run a browser.

- *A menu left open while the window narrowed still dropped focus.* Notes closes its menus on
  any resize and hands focus nowhere. `SplitView` acted only on focus inside the panel or on a
  dialog's `close`, and the menu is a `div`. The changelog line said menus were covered. Now,
  when the panel collapses and focus is on the page having last been in the panel, it goes to
  Show list. A press outside the panel now clears "last in the panel" as a focus does,
  because a press on the page's ground focuses nothing.
- *Check 3 did not sample when it said it did.* It pressed with the CDP helper, which pauses
  150 ms after the release, so its tries were at about 150, 250, 350 and 450 ms, not 0 to
  300. It now presses inside the page, starts its clock when the panel is marked hidden and
  records the times it measured. Its first rewrite started the clock at the press and read
  the field taking focus at 0 ms: the page had not rendered yet. That was the check, not the
  application.
- *Measured after both:* four checks, true three runs of three. Against `e80732e` all four
  false; against `c2f4d3f` 1 and 2 true, 3 and 4 false.

**The fixtures.** xAI is added to the fixture's providers and credential slots as the
registry lists it: a client, no key. `chip-menus.mjs` drops the row it appended inside
check 2. Settings > Transcription now draws "Add another cloud service" in the fixtures;
the sweep's screenshot shows the fold closed, and nobody opened it. `stubInvoke`'s `append`
has no caller left and is kept with its test.

**Measured, in headless Edge against dev fixtures, not in the Tauri window.**
`tools/visual-check/list-panel-focus.mjs`, three checks at `c2f4d3f` and four after the
review, as above. `run-all.mjs`: 36 of 36, at `c2f4d3f` and again after the review's fixes. Frontend
typecheck, 648 tests, the production build, the contract audits and both generator checks
pass. No Rust file changed and the Rust gates were not rerun.

## 2026-12-03 — Every browser check run once: six scripts failed, one of them rightly, and one command now runs them all

KNEG-579 said nothing runs the scripts in `tools/visual-check` and that how many pass was not known.
This entry is the count, the causes, and the runner.

**What the folder holds.** The issue said "about fifty scripts". There are 50 `.mjs` files that are not
tests. 35 are fixture checks. The other 15 are ten modules the checks import, four that drive or start
the real application (`app-windows`, `notes-smoke`, `summary-smoke`, `start-app`), and
`design-compare`, which needs design boards that are not in the repository.

**The census.** All 35 were run once at `99ba51e`, in headless Edge against the dev fixtures. 29
passed. Six scripts failed, with seven causes between them:

| Script | Cause | Kind |
| --- | --- | --- |
| `chip-menus` | Walked to a greyed "Corti" row. `f34f231` made the fixture's Corti a provider with no client, which the route menu does not list. | stale |
| `speaker-rename-form` | Expected the label in Tiny5. Compact labels are Ndot 57 since `d8dfe15`. | stale |
| `transcript-column`, check 15 | Waited for 1,500 lines. Since `f34f231` a long transcript is drawn 128 lines a page. | stale |
| `transcript-column`, check 3 | Read the Follow chip before the setup scroll had released Follow. False 5 runs of 8, in the second colour scheme only. | race in the check |
| `task-loading` | Read the placeholders' first state over two round trips that can outlast the 150 ms before they show. Failed 3 runs of 4. | race in the check |
| `follow-ups` | Waited for `.control-start` after pressing the Meetings pill; Dictation has one too, and the pill navigates asynchronously. Failed 1 run of 4, and not in 40 isolated tries, so the mechanism is read from the code, not caught in the act. | race in the check |
| `folder-sharing` | Focus fell to the page after the Share folder dialog closed. | the application |

**What the later passes found.** The first pass through the runner on the merged tree was 35 of 35.
The second failed `task-loading` at a step the repair had not touched. The third failed
`level-meters`, which had passed the four runs before. Both were races in the check:

- `task-loading`: after pressing the Dictation pill it waited for `.task-arrival`, which the Meetings
  page it was leaving also has. Caught in 1 try of 80, and it failed 1 run of 11 in the script. It now
  waits for a chip only Dictation has.
- `level-meters`: it sent one level reading, waited for the meter to show it and 150 ms more, and then
  read the meter. A reading goes stale after 400 ms by design, and the wait takes about 165 ms on an
  idle machine. With a 300 ms stall added, four of its six checks go false. It now sends the reading
  again just before it reads.

So five of the nine causes were races, and two passes of four turned up a new one. The fourth pass,
on the final tree, was 35 of 35. One clean pass does not say the races are all found.

**The one the application got wrong.** `FolderSharing`'s `onClose` gave focus back to the button that
opened the dialog and, if that did not take, to the list toggle. Since the list panel slides shut
(`67a0716`), `.list-panel[hidden]` keeps `visibility: visible` for 0.4 s. Measured: closed inside that
time, the opener took focus and lost it to the page 316 ms later. `onClose` now asks whether the opener
is inside a hidden element instead of trying it. The check is unchanged. A person would need to narrow
the window and press Escape within 0.4 s to meet it, so this is small. The same mechanism can apply to
anything else that returns focus into the panel as it hides; that is not measured and is KNEG-581.

**Repairing a check without loosening it.** Each stale check now measures what the screen does. Each
racing check waits on the thing it raced, not for longer:

- `chip-menus`: the app still greys a provider with no key; only the fixtures lost one. The invoke stub
  can now append rows to a list a command returns, and check 2 appends xAI as the registry lists it.
  The alternative was to give the fixtures a keyless provider again. That is the better end state,
  because the fixtures now show neither that row nor Transcription's "Add another cloud service" fold.
  It was not done here because it changes what every screen and a dozen checks see. It is KNEG-580.
- `transcript-column` 15 expects the first page: 128 lines in two sections, "Lines 1–128 of 1500",
  Previous off and Next on. Its first-paint timing was also wrong, and silently: it timed from every
  page request and from the first line of whatever note Notes opened first. It read negative. It now
  times from the last page of the rows and read 77 to 101 ms over four loads.
- `task-loading` records the first state in the page as the loading layout mounts.

**The runner.** `node tools/visual-check/run-all.mjs` starts the fixture server on a free port, loads
the page once, runs the 35 in sequence with the arguments each takes, and exits 1 if any failed.

- Sequential, because several checks measure timing and three choose their own Edge port.
- The first load is the guard. Nothing runs unless the title bar and `window.kw` appear, and only the
  dev fixtures define `kw`. The checks press every button, so they must not meet another page.
- `run-all.test.mjs` needs no browser. It fails when a `.mjs` file in the folder is in neither the list
  of checks nor the list of files not run. CI's Contracts job runs it. That is the part of this that is
  automatic: a new check cannot be left out of the runner unnoticed.
- Not a CI job. A full run is about 18 minutes, CI minutes are limited, and whether headless Edge is on
  the runner image is still not checked. So a screen can still change and its check go stale until
  somebody runs the command. That is what remains of KNEG-579.

**Two things review changed.** The brief told the runner to stop a timed-out check with `killBrowser`.
That kills the root process first and then asks `taskkill` for its tree, which is the wrong order when
the root is a check's Node process and the thing to reach is the Edge it launched. One timed-out run
left nothing behind, but an Edge left on the shared debugging port would be driven by the next check.
The runner now kills the tree from its live root. And my replacement snippet for check 3 left out a
comment, so the worker removed it; the second round put it back.

**Verified, in headless Edge against dev fixtures, not in the Tauri window:**

- Through the runner, four full passes: 35 of 35, 34 (`task-loading`), 34 (`level-meters`), and 35 of
  35 on the final tree at `94413a0`. `task-loading` then passed 30 runs of 30 on its own, and
  `level-meters` held with the 300 ms stall that broke it before.
- Before merging, each repaired script on the worker's tree, `folder-sharing` 3 runs of 3 with the fix.
  The racing ones more often: `task-loading` 9 runs of 9 (6 in a scratch copy with the same edit, 3 on
  the worker's tree), and `transcript-column` check 3 8 runs of 8 in the scratch copy.
- The runner: a check held to 25 s was reported as timed out, the next check passed on the same port,
  and no Edge or Vite process was left. A URL that serves no fixtures stopped it with exit 2.
- Frontend: typecheck, 648 tests, the production build. Eight contract audits and generator checks exit
  0, and 33 tool self-tests pass. Rust, with no Rust file changed: fmt, Clippy with warnings denied on
  1.99.0, and 2488 workspace tests. These ran at `1a5bce7`. The two commits after it change one check
  script each, which no test reads; the tool self-tests were run again after each.

**Not verified:**

- The share dialog's focus in the application itself.
- The runner's Ctrl+C path, read from the code and not pressed. The runner on a cold Vite cache, which
  is what the 120 s warm-up is for. The new CI step on CI: nothing is pushed.
- Whether other checks race. A race shows only when it loses. Five were found because they lost on the
  day, two of them only on a second and third pass.

Built through `/codex-orchestrator`: two Codex workers (`gpt-6.1-sol`) in parallel, one for the runner
and one for the repairs, one repair round each, then two one-file tasks for the later races. None could
start a browser in its sandbox, so I traced the causes, tried each repair in a scratch copy first, and
ran every browser check.

## 2026-12-02 — Three deletions ask first, and two browser checks that had gone stale run again

Two items from KNEG-577, the list of what the 2026-11-24 design review left for later.

**The three deletions.** Clear history, Calendar's Disconnect and Forget voice ran on one press with no
undo. Each now asks in the application's confirmation dialog (`askConfirm`), with the action named on a
destructive button. The sentences say what the Rust removes, read from the code:

- `history_clear` deletes every row in `transcriptions`, while the page lists twenty. So the question
  says "not only the ones listed here".
- `calendar_disconnect` deletes the stored sign-in, the account's events and calendars and its sync
  record. It does not touch notes, so the question says so.
- `known_voice_delete` deletes the `speaker_profiles` row. Names already saved in notes stay.

**Where the question is asked.** Before the screen's busy wrapper, not inside it. Calendar's and Known
voices' wrappers disable their buttons while they run. Asked inside, the pressed button would be
disabled while the dialog is open and the browser could not give focus back to it on a no.

**Left as it is.** The calendar's Remove for a leftover connection, and a provider key's Clear, still run
on one press. Neither was on the review's list. After a yes, the button that was pressed can be gone
(the list is empty, the account is disconnected), and focus then falls to the page. That was so before
this change and is not fixed by it.

**Why `three-issues.mjs` failed.** Two steps drove controls the screens no longer have:

- Transcription: it waited for a "Corti tenant" field. `f34f231` (2026-11-26) removed Corti's fields
  from that screen. The step now uses the screen's one remaining draft, the key form on a cloud card.
- Calendar: it typed a client ID, pressed Tab and expected a save on blur through
  `calendar_set_client_id`. Since `174fa89` that screen saves only on Save changes, through
  `calendar_set_custom_client`. The step now presses Save changes.

On 2026-11-24 only the Calendar step failed, because the Transcription field still existed then.
`known-voices.mjs` was stale as well: it waited for "awaiting validation", which Settings stopped
drawing in `d64d449`. Found because Forget voice is pressed there.

**The cause behind all three** is the one the KNEG-577 comment named: the browser checks are not in CI,
so a screen can change and its check is not run. That is not fixed here; it is KNEG-579. The other
scripts in the folder were not run, so how many of them pass today is not known.

**Verified, in headless Edge against dev fixtures, not in the Tauri window:**

- `destructive-confirms.mjs` (new): six checks, a no and a yes for each action, all true. Run against
  the commit before the change, all six are false, so the check does see a missing question.
- `three-issues.mjs`: 28 groups pass, light and dark. `known-voices.mjs` and `calendar-settings.mjs`
  pass.
- Frontend: typecheck, 648 tests, the production build. The six contract audits exit 0. Rust, with no
  Rust file changed: fmt, Clippy with warnings denied on 1.99.0, and 2488 workspace tests.

**Not verified:** nothing was pressed in the application itself. The dialog there is the one Discard
recording and Delete forever already use.

Built through `/codex-orchestrator`: one Codex worker (`gpt-6.1-sol`), one round, no repair. The worker
could not start a browser in its sandbox, so I ran the browser checks.

## 2026-12-01 — The note is saved before the whole-recording pass; two of the three issues had no code left

Asked to implement KNEG-562, KNEG-563 and KNEG-564 together. I had offered them from their titles, as three
ways a meeting ends with no note. Read in full, two were already built on 2026-11-20 and open only for
checks at the tray: Quit asks during a meeting (KNEG-563) and a second copy is refused (KNEG-564). The one
with code left was the second half of KNEG-562. Nothing was written for the other two.

**What was left (KNEG-562).** Nothing about a meeting reached the database until its whole-recording pass
had finished. A process that ended during the pass left a recording, a marker and a notice at the next
launch, and no note. The speaker-label change of 2026-11-17 had moved the step after it, not this one.

**What was built.** Stop saves the note before the pass, with what was typed and the running transcript,
and a claim (`meeting_provisional_notes`, migration 0020) naming the note the recording belongs to. The
recording stays unattached until the pass is in, so every existing rule about a recording with no owner
still holds: it is listed, raised when cut short, recoverable and deletable. When the pass finishes the
note is completed in place, body untouched. If the application closed first, Recover completes the same
note. The rules are in `docs/KNEG_316_MEETING_RECOVERY.md` § The note saved at Stop.

**The alternative, and why not.** A job on the note with its own worker, as speaker labels have
(`note_speaker_jobs`). It would have let Stop return at once. It would also have let a new meeting start
while the last one's pass was running on the one local model server, which today cannot happen because the
meeting is still finishing; and the note would have needed new states with their own Retry and Continue.
Keeping the pass inside Stop changes nothing a person sees on the way through, and the Recover that
already exists is the retry.

**Three sentences the change made untrue.** The Quit question said a meeting being saved "has no note
yet"; the help under the interrupted recordings said Delete removes the notes for good; one error did not
say what was left. Found by reading the first patch against every sentence that describes the state it
changed, not by a test, and fixed in the same commit. The first brief had told the worker not to touch
`quit.rs`, which was my mistake.

**Not kept from the old behaviour.** A recording recovered into the note saved at Stop loses the two
"Recording sources" lines that note had: recovery writes its own details. Small, and not fixed.

**Measured (KNEG-564), once.** A second copy of the debug build, given the data folder of a copy already
running, logged that another copy was using the folder and ended within a second; the first kept running.
That is the lock in `single_instance.rs`, in the application. The plugin's half, a second launch of an
installed build bringing the first window forward, was not run: a development build with no profile opens
the real data folder.

*Not verified:* anything about the new note in the application. No meeting was stopped on this build, no
process was ended during a pass, and Recover was not pressed on the result. `keep` joins the tested pieces
and has no test of its own, because nothing outside a running meeting can call it. A meeting opens the
microphone, and I did not record the room without being asked to.

## 2026-12-01 — A review of the three: the live join lost words two ways, and a finished row could vanish

A second reviewer (one Codex session, `gpt-6.1-sol`) read `cd6cb38` and reported four findings. All four were
checked against the code and are fixed here, by two Codex workers under review; a fifth defect was found by
measuring the first fix. Nothing was found in the `[BLANK_AUDIO]` change or the migration, which the reviewer
ran on an in-memory database after the eighteen before it.

**The join dropped words a window had heard (KNEG-542).** An overlay was accepted at 60% agreement, and the
previous window's held words inside it were then dropped on the assumption that the next window had heard the
same audio better. Two similar utterances in consecutive windows broke that: "we should agree on the budget
now", then "we should agree on the schedule next", showed only the second. Text cannot tell the same audio
heard twice from two similar sentences. The provider could: it already ran the speech finder on every window
(KNEG-410) and kept only "some or none". The spans now reach the seam.

- With both windows' speech known, a join is tried only when there is speech in the two seconds they share,
  and is no longer than that much speech allows. Words are held only when speech runs to the window's edge.
- With either unknown (no finder, or a failed search), a held word is replaced only when the next window
  confirms it. Otherwise both are shown. That path shows more words and loses none.

**The first fix lost a different word, found only by running it.** Against the real server, with the finder:
"... the road map." then "topic is the roadmap. The first release ..." showed "... the road map. first
release". Whisper split one word two ways, the overlay's last positions disagreed, and the new window's word
opposite them was skipped as a repeat. The rule added: the new window's words after an overlay's last agreeing
position are always new. This was not in the review and no unit test of the first fix would have shown it.

**A finished row could be overwritten in the interface (KNEG-542).** A row the provider stopped adding to kept
`is_final: false`, so the interface held it open and replaced it when the next row began with the same text
("Yes." then "Yes. we should continue"). I had listed this as a limitation; the reviewer reproduced it with the
real fold. Every row is now delivered as final when it ends, and the frontend needed no change.

**Measured after both** (`tests/live_stitch.rs`, `ggml-base`, the pinned server; one pass hears 125 words of
the passage and 64 of the fixture four times over):

| live view | passage | fixture |
| --- | --- | --- |
| the windows as they came | 210 | 98 |
| joined, speech finder attached | 126 | 66 |
| joined, no speech finder | 128 | 71 |

With the finder nothing the one pass heard is missing; the windows heard three words of the passage
differently ("3 weeks", "the size", "road map"). The entry below says 125 and 64 for the first join; those
counts were right and hid the losses, which is why the test now prints the rows as well as counting them. Its
assertion is still a count.

**The fixture search could not do the feature's main case (KNEG-538).** "anna budget" found nothing in the
browser fixture, which matched the whole query as one substring. The matching is now a pure function with
tests. Only the fixture was wrong; the application was not.

**Search ran a query it then discarded (KNEG-538).** The note-level query ran before the speaker query even
when speaker hits filled the limit. It now runs only when there is room. No time was measured.

*Not verified:* a recorded meeting in the application. The case the spans were added for, two similar
utterances in consecutive windows, rests on unit tests; the measured passage does not contain one.

## 2026-12-01 — Three from the backlog: the blank marker, a speaker's lines, and the live seams

Three unrelated issues, done in one sitting. None has been seen in the running application; what each rests on
is said under it.

**`[BLANK_AUDIO]` was typed and saved as a dictation (KNEG-576).** It is whisper's own output for audio it hears
nothing in, so the server returns it as text, and `interpret` only squeezed whitespace. It is now taken out
where the local server's answer is read (`spoken`, `crates/transcription-core/src/local.rs`), so dictation,
import and meetings all lose it, and a row or a word that is only the marker is not a row or a word. Only this
one marker: `[MUSIC]` and the like have not been seen and are left alone.

Removing it exposed a second thing. A local model that hears nothing answers `Inference::Empty`, the executor
turns that into `TranscriptionError::LocalEmpty`, and dictation recorded that as a *failed* dictation with a
history row, while a cloud provider's empty answer was "nothing to transcribe". Both are now one outcome,
`Outcome::NothingHeard`, which the Dictation page shows as "Nothing was heard, so nothing was inserted." It is
not `NothingToTranscribe`: that one says nothing was sent, and here the recording was. The owner chose saying
so over dropping it silently.

*Not done:* the floating microphone shows nothing for it, as it shows nothing when the gate skips a silent
recording. *Rests on:* unit tests on the response shapes, written by hand from the marker as it was found in
history. No recording that makes whisper return the marker was made, so the token shape inside a timed row
(` [`, `BLANK`, `_`, `AUDIO`, `]`) is believed, not seen; if it is otherwise the row's words are dropped by the
existing spelling check and the text is still right.

**Search finds what a named speaker said (KNEG-538, its first part).** `note_segments_fts` gets a second
column, the row's speaker name, in migration `0019_speaker_search.sql`. The name is one a person gave: typed on
the segment, or given to its label in `speaker_mappings`. "You" and "Speaker 2" are not indexed. Names live
outside the transcript, so three triggers on `speaker_mappings` re-index the note's rows on a rename.

`notes::search` asks the row index for rows that hold every word between text and name, with at least one in
the name. Decisions the issue left open, made here:

- *Where it lives:* the search that exists. No filter and no page per person.
- *Order:* notes a named speaker spoke in come first, most recently changed first, then the notes that hold
  the words anywhere. A name is a narrower thing to type than a word.
- *What a hit opens:* the speaker's best matching row, the earlier on a tie, as a word hit does. One hit a
  note. "Everything Anna said" as a list is not built.
- *People and speakers stay separate.*

The hit carries the row's speaker name, and the title bar and Notes show it before the snippet.

*Not done:* the second part of the issue, the same person across notes without naming them in each, which
waits on Known voices (KNEG-319). *Rests on:* tests against an in-memory migrated database, the rename,
removal, transcript-rewrite, placeholder and Trash cases among them. The migration has not been run on a
profile with real meetings.

**The live local view no longer repeats the words two windows share (KNEG-542).** `kw_meeting_core::stitch`
lays the end of one window's words over the start of the next and keeps one copy, holding each window's last
two words until the next has heard them. The provider now sends rows that grow, one event per row, which the
live view already renders by replacement, so nothing changed in the frontend.

The issue proposed joining on word times. Measured first, as it asked (`tests/live_stitch.rs`, `ggml-base`,
the pinned server, 2026-12-01):

| 56 s of synthesised English, 125 words in one pass | words shown |
| --- | --- |
| the windows as they came | 210 |
| joined on text, bounded by word times | 134 |
| joined on text alone | 125 |

Word times inside five seconds were off by up to about a second, and bounding the join by them cut three
correct joins short. They also cost `verbose_json`: 1.5 to 1.8 s a window against 0.8 to 0.9 s. The bounded
join was not kept, and the windows are still asked for text. On the test fixture four times over: 98 words as
they came, 64 joined, 64 in one pass.

*What it cannot do:* the same word on both sides of a short pause is shown once; a seam whisper heard two ways
is shown both ways; a row's time is an estimate. The saved note still comes from the whole-recording pass.
*Rests on:* the two measurements above, one synthesised voice and one model. No meeting was recorded, so the
live view has not been watched doing it, and no second speaker, other language or larger model was tried.

**Not run:** the application. Everything here is tests and one measurement against the real server.


## 2026-11-25 — A review of the fourteen commits: four defects, all in the UI work

A second reviewer (one Codex session, `gpt-6.1-sol`) read the fourteen commits of 2026-11-24 as one diff,
`d51f70a..b91aff9`, and reported six findings. Each was checked against the code. Four were defects and are
fixed here. All four were in the one UI commit, `d64d449`; nothing was found in the five fixes before it, though
the reviewer could not run Quit, the Job Object or the startup message box, so those still rest on the checks
recorded in the entries below.

**A key typed for one provider could be saved under another (KNEG-572).** `ProviderKeyForm` kept the typed key
in component state and wrote it to whichever slot it was handed. Under a select, React keeps the instance when
the provider changes, so the text typed for A was still in the field, and Save, Enter or the unsaved-changes
dialog stored it under B. Three of the five call sites were open to it: the setup card and both forms on
Cleanup & summaries. The fix is in the component, not at the call sites: the exported form renders its body
keyed by slot. A key typed and not saved is dropped when another provider is picked. That is deliberate; it was
the first provider's key.

**The setup card closed itself after the first dictation (KNEG-329).** The page re-reads "is setup pending"
after every dictation, and one history row makes that false, so the card went before its third step could show
what was heard. A comment beside the line said the card stayed open until Done. It was written from intent and
never checked: a first dictation through the card is on yesterday's not-verified list. Once shown in a visit the
card now stays until Skip or Done.

**"Use Corti for dictation" did nothing (KNEG-329).** The card offered the button for any service with a key.
Corti needs an environment and a tenant too, so the route menu has no choice to make for it, and the handler
returned without a word. The card now asks the route menu's own choices; where there is none it says the
service needs more than a key and offers Open Transcription settings. One test runs through the real
`routeMenu`, so the card and the menu cannot drift apart.

**Delete could leave typed notes behind and report success (KNEG-575).** The WAV went first, then the notes,
plan and marker through calls that only log a failure. A recording is listed only while its WAV is there, so
notes that could not be removed were left on disk with nothing that lists them. Yesterday's comment recorded
audio-first as a decision, made so that a failed delete left the recording recoverable with its notes. That
weighed the wrong failure. The order is now notes, plan, WAV, and the first failure is returned with the
recording still listed. The cost is stated in the code: if the notes go and the WAV then cannot, the recording
stays listed without them, after a question that asked to delete both.

**Not acted on.** With one to three recordings and no note, the list is open and there is no Review button. The
approved plan said one row with Review; keeping up to three open was a choice made while building, written in
the docs but never put to the owner as a deviation. It is the owner's to rule on (KNEG-575). The reviewer also
noted that each delete rescans the whole folder. True, unmeasured, and small at the sizes seen (24 recordings on
the owner's profile); the rescan is what holds delete and the list to one rule.

**How it was done.** Two Codex workers in the worktree pool, one for the Rust and one for the three frontend
fixes, from briefs that fixed the design. One repair round on the Rust: two error sentences said typed notes
"were deleted" for recordings that never had any.

**Verified.**

- On the merged tree with CI's toolchain: frontend tests 628 passed, typecheck and build; workspace tests 2396
  passed; the `tauri-test` lib run 655 passed; Clippy clean on 1.99.0; the contract audits and both generator
  checks.
- **Read by instrument in headless Edge against dev fixtures**, not in the Tauri window: a key typed for Mistral
  is gone when Corti is picked and nothing is stored for Mistral; on Cleanup & summaries a key typed for
  Anthropic is gone when OpenAI is picked and nothing reads as unsaved; Corti with a key shows the sentence and
  no Use button, Mistral shows Use; the card stays after a re-read with pending false, and Skip closes it. The
  same script against `b91aff9` shows all three defects, so it tells the two apart.
- `summary-setup` and `settings-return` pass.
- The delete order by unit tests only: a directory standing where the notes file, or the plan, would be.

**Not verified.** Any of it in the Tauri window. A real first dictation through the card, as before. A delete
against a file that a real program holds open.

Nothing was pushed.

---

## 2026-11-24 — The design review's six: Settings cut down, Meetings' Start back in view, a first run

A design review of the running application scored it 22 of 40 (`.impeccable/critique/`, not in this
repository's history). The owner chose its six P1 issues, and ruled on four things first: the audience is a
technical user, so the precise vocabulary stays and its volume and place change; the approved look stays; Settings
is fixed in place, twelve screens with the names they have; unbuilt features are hidden outright; and an
interrupted recording can be deleted.

**Two of the review's findings were wrong** and were not acted on. The speech-model list was already sorted, and
six text models are flagged recommended, one per family, not two.

**Hidden, not deleted (KNEG-571).** Shortcuts lists only the actions Rust does not report as unhandled, which
today is dictation alone; four cards with a red "… is not built yet" beside a working field are gone, and the
headings are names where they were ids ("chat-agent"). Providers lists a custom endpoint only when something
reads its key, and a company account only once one is set up. The Apple Calendar row and the Tinfoil rows are not
drawn. Known voices is not drawn until it can be used. The rule everywhere: whatever is already set up on a
profile stays visible, so no saved setting becomes unreachable. Twelve settings keys and eight manifest entries are
now `reachable: false`, with the reason, so the manifests say what the screens do.

**A key where the service is chosen (KNEG-572).** `ProviderKeyForm` is the Providers page's field on its own. It
stands under the provider on Transcription, Meeting settings and Cleanup & summaries. Providers keeps its own
form: that one opens a row at a time and resets the page's connection test, which a field under a select has no
use for. The plan said Providers would use the shared one; it does not, and the difference is deliberate.

**Lists in parts (KNEG-573).** Speech models and text models come as Installed, Recommended, then the catalogue
behind a fold. The text models' fold has a search and family headings. Transcription draws a card only for a
service with a key or the one in use; the rest are under "Add a cloud service". "Recommended" is the registry's
flag and the label says no more: memory and processor do not reach the frontend, so nothing is sized to this
computer. The dev fixture drew no text-model list at all (its platform was "not published") and two of that
screen's commands threw for want of a stub; both are fixed.

**Verification lines, to Diagnostics (KNEG-574).** The capture-session interface, the display-affinity readback
and the per-application evidence moved to a "meeting detection" section there. Meeting settings keeps the switch,
the two lists, and a folded list of what is running, because the names in the lists are copied from it. The two
provider catalogues are one closed fold each. The speaker-label cost is one sentence, with the measurements
folded; it said "measured on this machine", which was true of the machine it was written on and no other.

**Meetings (KNEG-575).** Start recording was cut off by the fold at 1280x800. Nothing set the tile's height: it
stretched to the options card beside it, which has grown with every note added since the 2026-11-04 measurement,
and Start is pinned to the tile's foot. The idle 00:00:00 clock is gone and the tile keeps its own height.
Recordings with no note are one row at the head of Recent, where each was a card ahead of every saved meeting;
they stay first, as KNEG-562 ruled. A new command, `meeting_delete_recording`, removes the audio, the typed notes,
the plan and the marker. It makes the same check recovery makes and is refused while a meeting is being recorded,
saved or recovered. Without it a recording that transcribes to nothing could never leave the list.

**A first run (KNEG-329).** `dictationReadiness` now says a cloud service with no key is not ready. A new
profile's route resolves to OpenAI with no problem, so the page read "Press … to dictate" and the first dictation
failed at Stop. A setup card on Dictation gives three steps: where speech becomes text, a five-second microphone
check, and a first try shown in the card. It installs nothing and sends nothing; it is closed for good by Skip or
Done, and never shown to a profile where a dictation has worked (until 2026-12-05 any history row ended it, so a
failed first try did too; see that day's entry). Its first step is done by the readiness check's own
reading, so the card cannot say ready when the page does not.

**Verified.**

- Frontend tests 622 passed; workspace tests 2392 passed; the `tauri-test` lib run 651 passed; Clippy clean on
  1.99.0; every contract audit and tool self-test CI runs.
- **In the application, on a throwaway profile, read by instrument** (`target/ui-p1`, a debug build with the
  frontend embedded): the setup card on a fresh profile, "0 / 3", step one reading "OpenAI is chosen, and it has no
  key yet", the page's title saying the same; Skip remembered. On Meetings, Start's bottom edge at 679 of 800px
  and no idle clock; five recordings behind Review; one deleted, with its typed notes and marker gone from the
  folder; Cancel leaving the rest; Delete all removing them; `../knegiswhisper.db` refused and the database still
  there.
- **Seen in headless Edge against dev fixtures**, not in the Tauri window: every changed settings screen in
  light, the setup card in light and dark, Start at 672 of 800px and 655 of 720px.
- `local-models`, `meeting-plan`, `settings-return`, `summary-setup` and `shell-title-bar` pass.
  `local-models` was updated for the two parts.

**Not verified.** The microphone check and a real first dictation through the card: neither was run, the first
because it opens the microphone and the second because it needs a model or a key. A key saved through the new
field against a real provider. The settings screens in the Tauri window on the owner's profile. A window narrower
than 1000px for the setup card. No before-and-after count of controls on one profile: the review's numbers were
taken on the owner's data and these were taken on fixtures, so they are not compared here.

**Found on the way, not fixed.** `tools/visual-check/three-issues.mjs` fails at its Calendar step, waiting for
"Synthetic calendar failure", and fails the same way on `dev` before any of this. The step it reached before that,
Corti's field, did need a key stored first, and that is updated.

Nothing was pushed.

---

## 2026-11-24 — Five fixes: the exit, a failed start, the servers, the import report and the CAM++ address

Five issues that needed no decision from the owner, done in one pass through the Codex orchestrator: five
workstreams from one base, each a worker's patch reviewed before it was committed, then merged into `dev`.

**The CAM++ speaker model downloads from a fixed commit (KNEG-546).** k2-fsa replaced the GitHub release asset
on 2026-11-19 with a file one byte larger (29,596,979 bytes, SHA-256 `98daf9bc…`). The scheduled pin check of
2026-11-23 failed on it, and by the code a new install of speaker labels fails its size and digest check. The
Hugging Face repository `csukuangfj/speaker-embedding-models` was changed the same day, but its earlier commit
`0743f301` still holds the original file. Measured 2026-11-24: downloaded from that commit, 29,596,978 bytes,
SHA-256 `357a834f…`, byte-identical to the copy this machine installed on 2026-09-03. So the address changed and
the weights did not, and nothing about Known voices moves. The registry generator overrides this one model's
`downloadUrl`; `model-pin` reads a single-file Hugging Face pin from the repository tree. No model is left on a
GitHub release, so `--verify-stated` no longer calls GitHub's API, which is what its second failure on
2026-11-23 was (HTTP 403, the unauthenticated rate limit). Run on the changed tree the same day:
`--verify --only 3dspeaker-campplus-en` matched, and `--verify-stated` passed over 57 objects.
**Not verified:** an install of speaker labels in the application.

**The exit waits for a dictation in flight (KNEG-568).** The wait is in the cleanup every exit passes through
(`automation::on_event`), inside its existing ten seconds, and not in `quit.rs`: a Quit with no meeting asks
nothing and goes straight to the exit, so a check there would have missed the common case. It polls the
session's state until it is neither transcribing nor inserting; the session goes idle only after the history
row is written. Once the exit has started, a press that would start a recording is ignored, while a key release
and a press that finishes an open recording still work. **Verified by unit tests only.** **Not covered:** a
dictation still recording at Quit is dropped as before, including the moment between the key release and
transcription starting, and a transcription that outlasts ten seconds is still lost, with a warning in the log.

**A failed start is reported (KNEG-570).** The body of the `setup` closure moved, unchanged, into `fn setup`;
the closure calls it and on an error reports and exits, so Tauri never sees the error and never panics.
`startup_failure` builds the message (what failed, its causes, where the log is) and on Windows shows a
blocking `MessageBoxW`, which needs no window. It exits as a refused second copy does, `cleanup_before_exit`
then `process::exit(1)`, because the exit handlers ask for state a failed `setup` never managed. `main` reports
a failed build through the same function. **Verified once by hand in a debug build:** with a directory where
the database file should be, a box titled KnegisWhisper showed the reason and the log's path, the log had the
error line, and the process exited with code 1. The moved body was compared with the old closure and differs
only in whitespace and trailing commas. The reason shown repeated "unable to open database file" three times,
because that step's error already embeds its own chain; the message is true and ugly (fixed on 2026-12-05,
see that day's entry). **Not verified:** a release build. **Not covered:** macOS and Linux print to stderr and show no box.

**Model servers and the diarizer end with the application on Windows (KNEG-569).** `kw_sidecar::job` holds one
process-wide kill-on-close Job Object. The program never closes its handle; Windows does when the process ends
by any route, and that ends every child in the job. Only children are assigned, so Explorer and the browser the
application opens are untouched. A failed assignment is logged and the child carries on, with the PID reaper as
the fallback. A PID record now outlives a normal Quit while its process does not, so the three `reap_stale`
wrappers log that case at debug. **Verified by a test on Windows:** a child started through `start` is gone
within five seconds of its parent calling `process::exit` without stopping it. The worker reports the test
fails with the assignment removed; that was not repeated here. **Not verified:** a real model server or the
diarizer at a real Quit. **Not covered:** macOS and Linux, and the moment between spawn and assignment.

**The import says what is true and reports what it left (KNEG-507).** The screen, the module doc,
`ARCHITECTURE.md` and the integration manifest no longer say the source is never written to. They say the
import only reads the database, and that SQLite may update the small `-shm` index beside a write-ahead
database. The report gains every source table outside the copy plan with its row count (token tables and
full-text tables left out), and per table the rows passed over as deleted. Counting a table the plan does not
know puts a source-supplied name into SQL for the first time: one statement, a count, quoted, on the read-only
connection, and the module's note says so. "What is copied" had listed voice fingerprints since `f526c8e`
stopped copying them. **Verified by tests**, including a write-ahead source held open whose main file and
`-wal` are byte-identical after the import, and a table whose name carries a quote and a semicolon. **Seen** in
headless Edge against dev fixtures, light and dark, not in the Tauri window. **Not verified:** a rerun against
a real `transcriptions.db`.

**What review sent back.** Four of the five went back once. Two were this run's own wording leaking into the
repository: documents that said a measurement was made "by the orchestrator", which means nothing to a reader
here. One was a user-facing claim stated more strongly than the code promises (that servers always end at Quit;
a failed assignment says otherwise). One was `#[rustfmt::skip]` put on `setup` and `run` so the moved body would
show as a small diff: the brief said "unchanged" and meant statements, not indentation.

**The bootstrap.** `kw-sidecar` had no Windows API dependency. Its manifest now declares `windows` with the
three features the job needs (`d3b568b`); 0.58 was already in the lockfile and nothing new was resolved. The
notices check passes unchanged.

**Gates, on the merged tree:** Clippy clean on 1.99.0, workspace tests 2388 passed, the `tauri-test` lib run
647 passed, the uninstall helper's 11 passed, frontend 601 passed, and every contract audit and tool self-test
CI runs. Nothing was pushed.

---

## 2026-11-22 — Fields that are typed in lose the focus ring

The owner asked why every search field and the note's title drew a blue line when clicked. It was the keyboard
focus ring: a browser matches `:focus-visible` on a field that is typed in when it is clicked too, so the ring
showed on every click. The same thing was found for `<select>` earlier and solved the same way.

**What changed.** Text inputs and textareas draw no outline. A field shows focus by its surface: it lifts to
`--panel` under a soft shadow, as the search fields already did. The transcript's Find field and settings
textareas gained that lift, and the meeting-name field on its coloured tile goes to full white. The note's title
has no box and shows its caret alone. Checkboxes, radios, sliders, file inputs, switches and every button keep
the ring, which for them shows only for keyboard use.

**Accepted cost.** Someone tabbing into a text field sees the lift and the caret, not a ring. CSS cannot tell a
click from Tab for these fields.

**Checked** in headless Edge against the dev fixtures: every visible typed field on Notes, Dictation, Meetings
and each settings screen was focused, and its computed outline and surface read before and after. None draws an
outline, and all but the note's title change surface. Tab to a button still draws the 2px ring. **Not checked:**
fields inside dialogs that were not opened (folder sharing, add a person, rename a speaker, new folder), the two
Google Calendar fields the fixture keeps closed, and the Tauri window itself.

`shell-title-bar.mjs` check 6 now expects no outline on the search field. Running it showed checks 4 and 5 had
been false since the list panel began to slide (`67a0716`, the same day): they read the hidden panel as visible,
because it now keeps its box and is taken away by `visibility` after 0.4 s. `panelState` reads `visibility` too
and check 4 waits out the slide. All twelve checks pass.

**Three more from the same sitting.** The transcript's Find field is drawn as the list panel's search is, a
`--wash` pill with no edge. Its Close button stood 2px past the column's edge and was clipped there on hover, from
a -6px margin kept from an older head; the bar now ends inside the column. And with no transcript column beside
the note (below 1280px, or the column hidden) the note's sheet scrolled away with the note, its rounded top going
under the title bar. `.notes-main`, which is the scroller there, is now the sheet: it has the fill and the
corners and stands still, and the Transcript tab's lines are drawn on it too, where they were on the page's
`--bg`. The scroller is the same element, so nothing that looks it up changed. Seen in headless Edge at 1400px
with both panels closed and at 1100px, on Notes, Transcript and Replay; not in the Tauri window, and not with a
notice showing above the note.

**The closed list panel.** The slide of `67a0716` hid the panel with a -280px margin, which left the main area
35px further in on the left than on the right; it is -315px, and both sides are 24px. With the panel closed and a
note open, the panel's toggle is on the note's date line, in the sheet's margin, and scrolls away with the note
(`NoteWorkspace`, `ListToggle`); it floated over the page's corner and stayed while the note scrolled under it.
Trash and a page with no note open keep the corner. There is one toggle at a time now: the panel's own is drawn
only while the panel is open. KNEG-515's rule, which indented the inline transcript's head to clear the floating
toggle, is removed with what it cleared. Measured in headless Edge: one toggle in each state, centred on the date
line, moving with it on scroll, and focus handed to the toggle that replaces the one pressed.

---


## 2026-11-17 — A meeting's note is saved before its speakers are analysed

Somebody trying v0.2.0 on their own Windows computer recorded a meeting with the Local windowed
model. The application closed at the end, by their account while speaker labels were being
worked out, and afterwards the meeting was not in it.

**What the code said.** Nothing about a meeting reached the database until the last step of
Stop: `keep` ran the whole-recording pass, then the speaker analysis, then created the note. The
analysis takes about five minutes per hour of recording. Anything that ended the process in that
time left no note. The recording, the typed notes and the plan were still beside each other in
the `meetings` folder and offered under Interrupted, but that row came after up to twenty saved
meetings, read "Not transcribed", and could sit under "No meetings saved yet.". Read from Notes,
the meeting was gone.

**What is not known.** Why the application closed. The diarizer is a child process and its
failure already degraded to an unlabelled note, so the application itself ended: a panic
somewhere (release aborts on one), memory, or a person closing something that showed no progress
for minutes. A release build logged to a console it does not have, so there is nothing to read.
The reporter's computer has not been examined.

**Why speaker labels became a job on the note, and not a guarded step inside Stop.** Wrapping
the step would have protected against the failure the code could already see. The loss came from
the order: the irreplaceable thing was written last. Saving first makes every later failure
cost only what it was working on. KNEG-487 had already recorded the same change as an
improvement; this report made it a defect.

**Why an unfinished job is not restarted at launch.** If analysing that recording is what ends
the application, restarting it would end it again on every launch. It is marked interrupted and
the note offers Retry and Continue without.

**Why the summary and the recording's deletion wait for the job.** The summary names speakers
and snapshots the transcript, so one made before the labels would be out of date as soon as they
arrived. The job reads the recording, so deleting it first would make the labels impossible. A
failed job keeps the recording for the same reason: it is the only way to retry.

**Why the window's notice needs a marker.** A recording with no note is usually left on purpose:
a quiet room keeps its recording. Raising every one of those from every screen at every launch
would teach people to dismiss it. An empty `.unfinished` file, written at Start and removed at
any ending the application sees, tells the two apart, and recordings made before it are not
raised.

**Why a log file, given the logging rule.** `SECURITY.md` already forbids logging secrets, audio
and full transcripts; that rule was written when the log reached a developer's terminal. The
file is local, bounded at about 10 MB, and sent nowhere. Without it this investigation had only
the source to go on.

**Also changed.** The diarizer is started with no console window, a deadline and bounded output,
and a missing `onnxruntime.dll` is reported before the process is started. `labelled` and the job
share one function for attaching turns to passages. The Analysing speakers stage is gone from
Stop's progress.

**What a second reader found.** A Codex review of the change, the same day, found five defects in
the job's edges, none in the order of the saves, and all five were real. A deletion that could not
be handed to `recording_state` was forgotten. A waiting summary kept progress made from the
unlabelled transcript, because its steps are kept by position and not by what they read. A job's
status that could not be read was taken for a cancellation, which left it marked as running with
nothing running it. A note restored from Trash had neither its labels nor its summary. And the
log's size was checked only at launch, so the bound this entry claims above was false for an
application left running. All five are fixed, each with a test for the case it was found in; the tests were not run against the
code before the fixes. The
restore's summary is queued after the restore and its failure is logged, not returned: a note
that comes back without a summary is a small loss, and a restore that fails because of one is not.

**Not verified.** Listed in
[the recovery document](KNEG_316_MEETING_RECOVERY.md#speaker-labels-after-the-save-2026-11-17):
no real meeting has been stopped with the job, and no real process has been ended during it.
Tray Quit and a second launch, left open here as KNEG-563 and KNEG-564, are the entry of
2026-11-20. The report itself is KNEG-562.

## 2026-11-20 — Quit asks during a meeting, and a second launch shows the first

Two ways to lose a meeting were left open on 2026-11-17, both read from the code and neither
reproduced.

**Quit (KNEG-563).** Tray Quit called `app.exit(0)` with no look at what was running. The shutdown
cleanup then called `MeetingRuntime::cancel`. While a meeting was being saved that call fails at
once, so the process ended before any note existed. While a meeting was being recorded it did
worse, and this was not in the issue: `cancel` is the person's own Discard, so it deleted the
recording and kept only what was typed. Nobody had been asked either time.

Quit now looks first (`quit.rs`). With no meeting it exits as before. While one is recording it
asks **Stop and save, then quit** or **Keep recording**. While one is being saved it asks **Quit
when saved**, **Quit now** or **Cancel**, and says that quitting now leaves the recording to be
recovered. A box closed with Escape stays: leaving is the choice that can lose something, so it is
never reached by accident. While a Quit waits, the tray's Quit line says so, and pressing it again
asks again, which is how the wait is cancelled or turned into quitting now.

The alternative was to wait without asking. It was rejected because a save that never finishes
would make Quit do nothing for ever, with no way out but ending the process.

The cleanup itself no longer discards. `MeetingRuntime::end_for_exit` closes the recorder as Stop
does and leaves the recording, the typed notes, the plan and the `.unfinished` marker, so an exit
that reaches the cleanup by any other road costs a recovery and not a meeting.

Speaker labels are not waited for. They are a job on a saved note, and one cut off by an exit is
marked on the note with Retry.

**A second copy (KNEG-564).** `tauri-plugin-single-instance` is registered before every other
plugin. A second launch shows the running window and exits before `setup`, which is where a second
copy did its damage: it reaped the first one's model servers, marked its running jobs interrupted
and cleared its scratch files. A debug build given `KW_AUTOMATION_PROFILE` is not guarded. The
plugin keys on the application's identifier, which a development build shares with the installed
one, and a profile moves the data folder, so that copy can do the other no harm; the disposable
smoke instance still runs beside the owner's application. A development build with no profile uses
the real data folder and is now refused beside the installed application.

A lock file in the data folder was the other design. It would have matched the harm exactly, a
second process over one database, with no exception to write. It was rejected because it cannot
bring the first window forward without inventing a channel between the two processes, and the
plugin has one on each platform.

**What a second reader found.** A Codex review of the change, the same day, found four defects and
one saving, all real, none reproduced in the application.

- *Stop and save* stopped the meeting without asking the meeting window for an edit it had not yet
  sent. The window saves a little behind the typing, and Stop closes the notes to further writes;
  the window's own Stop asks first. Quit now asks the same way (`flush_typed_notes`), and if the
  window does not answer or reports a failed save it does not stop the meeting: it says so and
  stays open. The exit cleanup asks too, for two seconds, and goes on without an answer.
- *Stop and save* and *Quit when saved* exited once the meeting was over, whether or not that had
  produced a note. `stop` now counts a meeting that ended as anything but saved, before it reports
  idle, and a Quit that sees the count move stays open and says the meeting has no note.
- A wait cancelled while it was reading the meeting's state could still exit, because it checked
  before the read and not after. It checks after as well, and the exit is taken in the same step
  as the last check.
- The plugin's Windows half exits only if it finds the first copy's signalling window. A second
  copy arriving after the first has made its mutex and before it has made that window is let
  through into `setup`. The gap is believed to be microseconds wide; it is read from the plugin's
  source and has not been hit. `single_instance.rs` closes it with a lock on a file in the data
  folder, taken first thing in `setup`: a copy that cannot take it exits before touching anything.
  This is the lock-file design rejected above, kept as the backstop it is good at and not as the
  thing a person meets. It also refuses two debug copies given the same profile.
- The wait read the whole screen status twice a second for one field. It reads
  `MeetingRuntime::state`, which is the phase and the live session and nothing else. Not measured.

**Not verified.** None of this has been run in the application. The decision, the answers, the one
question at a time, the wait, the reading of a notes reply and the folder lock are unit-tested; the
message box, the tray's Quit line, the notes handshake against a real meeting window,
`end_for_exit` and a real second launch are not, because the tray and the meeting runtime take the
real window handle and cannot be built on the mock runtime. The by-hand steps are in
[the recovery document](KNEG_316_MEETING_RECOVERY.md#quit-and-a-second-copy-2026-11-20).

**Found on the way, fixed.** The settings-key audit has failed on `dev` since `0d6be4d`: a test
added there wrote the summary setting through `kw_notes_core::summary::SETTINGS_KEY`, a name the
scanner cannot resolve. It now uses `summaries::SUMMARY_SETTINGS_KEY`, the same key under the name
the audit knows. The audits were not run before that commit, which is how it got through.

**Found on the way, fixed on 2026-11-24.** Quit during a dictation that was being transcribed lost
it: the audio exists only in memory (KNEG-568). Local model servers outlived Quit and were reaped at
the next launch (KNEG-569). A failed `setup` panicked, and a release panic aborts, so the comment on
`run` about reporting a startup failure held only for a failed build (KNEG-570). See the entry of
2026-11-24 for what each fix covers and what it leaves.

## 2026-11-16 — The repository is public, with rulesets

The owner made the repository public after publishing v0.2.0. They asked that nobody can force-push
or delete, and that every pull request needs their approval. The three rulesets are listed in
[repository rules](RELEASING.md#repository-rules).

**Why admins may merge without the approval, but only in a pull request.** GitHub never lets an
author approve their own pull request, and the owner is the only person with write access. A
required approval with no bypass would leave every `dev`→`main` pull request unmergeable. The
bypass is limited to pull requests, so a direct push, force push or deletion on `main` is refused
for the owner too. Approvals from people without write access don't count, so today nothing merges
without the owner.

**Why `dev` has no pull-request rule.** Work lands on `dev` by direct push. A pull-request rule
there would need an always-on bypass, and a bypass covers its whole ruleset, force pushes and
deletion included. If someone is ever given write access, `dev` needs a separate pull-request
ruleset.

**Why tag creation stays open.** Restricting it with no bypass would stop the owner tagging a
release. Moving and deleting a `v*` tag are refused, which `docs/RELEASING.md` already asked for
in words.

Workflows on pull requests from outside contributors now wait for approval for every outside
contributor, not only first-timers. The workflow token was already read-only and unable to approve
pull requests.

**What was checked, and what wasn't.** GitHub's rules endpoint lists deletion, non-fast-forward and
a one-approval pull-request rule on `main`, deletion and non-fast-forward on `dev`, and nothing on
other branches. That reads the configuration back; nobody attempted a refused push. An
unauthenticated `curl` of the release list the update check reads returned 200 with v0.2.0 and
v0.1.1; no installed app has sent that request yet (KNEG-558).

**Private vulnerability reporting** was turned on the same day. Until then the policy named only
"an existing private channel", which an outside reporter doesn't have. `SECURITY.md` and the
issue chooser's security link now point to the report form. The signed-out Security tab shows
**Report a vulnerability**; no test report was filed.

## 2026-11-13 — First real calendar accounts, and Outlook grants that didn't fit (KNEG-559, KNEG-82)

**What happened.** The owner registered both app-owned clients and connected real accounts to
a development build for the first time. Google worked on the first try. The first Outlook
Connect, a personal account, finished Microsoft's consent and the token exchange, and then
showed "Could not save or read calendar data".

**The cause.** The grant is saved as one Windows Credential Manager entry. `keyring` 3.6.3 stores
it as UTF-16 and refuses more than 2,560 bytes, so one entry holds 1,280 characters. A
Microsoft grant is longer than that. The tests used an in-memory store with no size limit, so
nothing caught it before a real account. The app also reported every storage error as the same
generic sentence, so the cause wasn't visible either. A temporary log line confirmed it on the
second attempt: "longer than platform limit of 2560 chars".

**The owner chose to split long secrets across several entries (`1112bad`, merged `ef4d7fa`).**
The alternatives were:
- Keeping only the refresh token in the entry. That shrinks it, but a Microsoft refresh token
  alone isn't guaranteed to fit, so it wasn't a fix on its own.
- Keeping the grant in a file encrypted with Windows' per-user encryption. That's what
  Microsoft's own sign-in library does, but it is a bigger change to the security model.

Splitting keeps the current model: every byte of the secret still lives in Credential Manager.
A secret that fits is stored as before. A longer one is written as parts first, then a manifest
in the original entry that names the parts and their SHA-256 digest. A reader that finds a
missing part or a digest mismatch reports an error and never returns a different secret. A
failed write removes the parts it added, and superseded parts are deleted only after the new
manifest is in place. The storage failure is now logged (`could not store the calendar grant`)
with the error but no secret. The design is in `docs/SECURITY.md` § Credentials.

**What the runs prove, and what they don't.** On the fixed build both personal accounts
connected, listed their calendars and synced events into the local copy. The runs are recorded
under R12 in `CALENDAR_PROVIDER_SETUP.md`. The Microsoft 365 work account stopped at its
tenant's administrator-approval screen. The Microsoft client has no publisher verification, but
whether verification would change that depends on the tenant's consent policy. Token refresh, reconnect, denial, the recording link and any release build are
still untested. The Google app is still in Testing, so only listed test users can connect it, and
their sign-in ends after 7 days.

---

## 2026-11-13 — The app tells people about a new release, once a day (KNEG-558)

**What was wrong.** The update check could never find a release, for three reasons:
- It refused to send anything without an updater public key, and the key was empty.
- It asked `/releases/latest`, which never returns a prerelease. `release.yml` drafts every release as a prerelease, so a release published by the documented procedure was invisible to it.
- It ran only when someone pressed **Check for updates**.

A v0.1.1 install could therefore only ever report "not securely configured". v0.1.1 is visible on GitHub only because it was promoted to latest by hand.

**The owner decided four things:**
1. No key for the notice.
2. A once-a-day check, on by default, with a switch.
3. The repository is made public before v0.2.0 ships.
4. An Open release page button.

**Why the key gate went.** The key existed to verify a downloaded update, and nothing downloads one. The notice links to the release page, and the person downloads the installer there and checks its hash, which they would do anyway. Keeping the gate verified nothing and meant no one was ever told. A verified signature stays required before any code downloads or installs an update, and the module doc says so.

**Why the release list.** Reading `/releases?per_page=30` and taking the newest semver tag means the publishing choice no longer matters: a prerelease counts, and so does a release not marked latest. The alternative was to change the procedure so every release is marked latest. That would have left a code path that silently breaks the day someone follows the old procedure. Drafts are skipped, and tags that don't parse are skipped rather than reported. A 404 gets its own state, "No public release could be found", so a private repository never reads as "up to date" or as a generic failure.

**How the automatic check stays at once a day:**
- 15 seconds after launch, and then hourly, the app decides whether a check is due. Deciding reads two settings and sends nothing.
- The attempt time is saved **before** the request, and if it can't be saved nothing is sent. So a broken database or a failing request can't turn the check into an hourly one.
- A failed automatic check never shows a window.

This revises a documented promise. `NETWORK_BOUNDARY.md` said launching sends nothing. It was already untrue for a queued summary (KNEG-343), and it now names both exceptions.

**Dismissal is per session, in memory.** A setting holding the dismissed version would have needed its own surface and writer for little gain. The cost: after a restart, a dismissed version can appear again, at most once a day. A manual check always shows it.

**Open release page builds its own URL.** The URL comes from `CARGO_PKG_REPOSITORY` and a tag that parsed as semver. GitHub's `html_url` isn't used, and the frontend passes no URL. That keeps the rundll32 path handed only `[0-9A-Za-z.+-]` after the fixed prefix.

**Two review findings, both fixed in a second round:**
- The docs worker had rewritten three hunks of dated bench records; they were restored.
- The new "nothing else is sent at launch" lines left out the queued summary; both exceptions are now named.

**Verified.** Unit tests with invented data cover release selection, the 404 mapping, the due rule, dismissal and URL building. Headless Edge against dev fixtures:
- the update card fits 392×104 in light and dark, with both buttons inside it;
- the Diagnostics section renders its switch, **Last automatic check** and Open release page.

On the merged tree (bd08522) every contract gate, the gate self-tests, tsc, 585 frontend tests, vite build, the built-asset scans, cargo fmt, workspace clippy with -D warnings on 1.90 and 1.99, the desktop crate's 589 unit tests and its tauri-test build (606) passed. cargo test --workspace was not run here; no other crate changed.

**Not verified:**
- the list request against GitHub;
- the automatic check in a real install;
- the browser opening;
- the notice in its real window;
- anything against a public repository, since today's is private.

v0.1.1 installs can't benefit, so their users must install v0.2.0 by hand.

## 2026-11-12 — Feature-audit fixtures and consistent settings fields (KNEG-556, KNEG-550)

The feature-audit self-tests reproduced four failures on base `d8dfe15`. Their negative cases
removed one Tauri boundary-test command, but the newer uninstall test and lint commands still
enabled `tauri-test`. The mutation fixtures now leave `windows-uninstall` enabled while isolating
the boundary-test command before removing or commenting it. A positive regression verifies that
the unmodified uninstall commands still enable `tauri-test` without the boundary command. The
manifest assertion includes both declared features. The audit and CI workflow are unchanged.

Settings fields use 44px for label/value rows and 36px for compact card controls, with the
standalone Vocabulary add field and button both 44px. Row labels align with the first field,
independently of explanations below it. Editable values use Geist; numeric fields use tabular
numerals. Ndot display labels, Doto clocks and counts, playback controls, and checkbox semantics
keep their existing styles and behavior. Company-account fields have persistent associated
labels and wrapping, accessible hints; secret fields remain masked. The unsaved-settings
dialog shares the confirmation dialog's filled actions. Its intended Stay focus is applied
after `showModal`, which otherwise overrides React's earlier `autoFocus` and chooses Save.

Validated in `codex/kneg-556-550`: all 15 feature-audit tests, all 186 contract/tool self-tests,
580 frontend tests, typecheck and production build; domain/settings/bundle scans, integration
parity and generated IPC freshness. A scratch headless Edge probe measured 172 visible fields
over eight settings screens in light/dark at 720x520 and 1280x800, including field heights,
row-label alignment, Geist form values, persistent company labels/hints, password masking,
dialog focus, Stay/Discard and horizontal overflow. Before/after captures and measurements
are in the worktree's ignored `.validation/`; representative screens were visually inspected.
The committed `tools/visual-check/settings-return.mjs` probe checks initial Stay focus as well
as its existing 13 navigation/draft scenarios, including Save and failed Save. These are browser
fixtures with invented data, not native IPC, live account, recording or installer validation.

---

## 2026-11-11 — One-click Google Calendar and Outlook, used by Meetings

The reconciled calendar plan of 2026-11-11 (its file in `docs/plans/` is not committed) is implemented on `dev`. Calendars connect with
KnegisWhisper's own OAuth clients, compiled into release builds from three environment values. Meetings shows what is
coming up, and a recording made during a calendar event carries that event. Nothing here has met a real account: no
client is registered yet, and that and the real-account checklist are the owner's next steps
(`docs/CALENDAR_PROVIDER_SETUP.md`).

**Google's desktop secret ships in the binary.** The owner chose it. Google's token endpoint requires the secret for
Desktop clients even with PKCE (community-reported, not measured here), and Google documents it as not confidential.
So `exchange.rs` sends it on the code and refresh grants only, never in the authorize URL, and the frontend never
receives it. A hosted token exchange was rejected (KNEG-328). Committed values were rejected because every fork would
sign people in under the owner's consent screen. Microsoft is a public client and carries no secret.

**Grants remember which client issued them** (`TokenBundle.client_id`). An unbound grant, which is every grant imported
from OpenWhispr and every grant from a custom client since cleared, reads "reconnect required" before any refresh is
tried. Without the binding, a refresh would send OpenWhispr's grant to our client and fail in a way nobody could
diagnose.

**Outlook left the beta endpoint, and both providers sync snapshots.** Per-calendar `events/delta` is beta-only
(KNEG-552), `/me/calendarView/delta` covers only the default calendar, and Google's unbounded `syncToken` sync can't take
a `timeMin`. Each sync now fetches [now − 24 h, now + 30 days) through Graph v1.0 `calendarView` and Google `events.list`,
both expanding recurring meetings. Times are normalised to UTC (KNEG-553) and declined events left out. Each calendar
commits in one transaction that prunes only rows overlapping the window. A migration for the user's own response was
rejected because sqlx refuses unknown applied migrations on downgrade; declined events are simply not stored. Rows an
older build cached are kept out of every reader by a snapshot version in the existing `lastSync` record, so no settings
key was added for it.

**Connecting has one commit point.** SQLite and the credential store can't share a transaction, so the order is: write
the new grant to `token_ref_for(email)`, then one transaction for rows, calendars, cleared cache, account and the
cleanup list, then delete superseded credentials. Names whose deletion fails stay on a durable cleanup list until a
retry succeeds; a slot a token row still references is never deleted. Disconnect now deletes the slot its row names,
so slots imported from OpenWhispr no longer survive it (KNEG-554), and leftover rows are listed with Remove. Two review
rounds found the one-commit design sound but Cancel incomplete: it couldn't stop a hanging token exchange, and could be
lost while the browser was spawning. Both are fixed.

**A browser that fails to open no longer ends the sign-in.** The plan returned `BrowserDidNotOpen { url }`, but
returning closes the loopback listener, so the URL could never complete. Connect keeps waiting and status carries the
sign-in link; Settings offers Copy sign-in link.

**Sync happens when Meetings opens**, at most once per 5 minutes per provider, measured from the later of an in-memory
attempt clock and the persisted `lastSync.at`. Never at launch, on focus or on a timer. Throttling in the frontend was
rejected: it can't coordinate two windows or protect Microsoft's rotating refresh tokens.

**A recording links at Start, never later.** Looking the event up at Stop or Recover could attach a different event to
a long or recovered meeting. So `plan_at_start` snapshots the event into the plan beside the recording, and every start
path shares it: Meetings, the offer's Record and the local API. Auto links only a single meeting-like event (invitees or
conferencing). Overlaps are offered and never guessed; an explicit choice is revalidated at Start and, if invalid, the
recording starts unlinked with a notice rather than a substitute. A plan that can't be written leaves the recording
unlinked in memory too, so Stop never saves a link Recover couldn't find. The local API's request is unchanged, and its
status response drops the new fields to keep its shape.

**Two contract slips, both caught by a worker stopping.** The meeting-link enums serialised `event_id` while every other
tagged enum is camelCase. The brief had left out `rename_all_fields`, and the frontend worker refused to build against
it. The IPC types test now fails on any generated snake_case field. The `tauri-test` build also broke on a stale caller
that no brief's verification compiled; the full gate run found it.

Verified on the merged tree (`9678cd5`): every contract gate except the gate self-tests, `tsc`, 580 frontend tests,
`vite build`, the built-asset scans, `cargo fmt`, and clippy with `-D warnings` on both the local 1.90 and 1.99
toolchains. At that revision the gate self-tests failed on `feature-audit`'s fixtures: `windows-uninstall` was
declared in `ba0b8b5`, before the base `956532c`. KNEG-556 corrects those fixtures (2026-11-12 entry above).
The workspace test run was stopped by the machine running low on
memory before it finished. The same Rust passed `cargo test --workspace` at `8808e2f`, and `tauri-test` (607 passed) in
the final fix's slot. Three visual checks ran in headless Edge against dev fixtures: Settings > Calendar 24/24, Meetings
calendar 78/78 (1280×800, 720×520, a dark pass) and the pre-existing meeting-plan 5/5. Not verified: any real consent,
refresh, sync or recording against a real account; the floating panel and event delivery in the real Tauri window; and
a downgrade on a copy of a profile.

---

## 2026-11-10 — Fields, dropdown lists and dialogs outside the settings column, in the new style

The owner said some input fields didn't match the new design. A field-by-field sweep of every screen and pop-up found the
mismatched ones all sat outside the settings column. The pill style was attached to `.content`, and the Notes screen and
its dialogs aren't under it, so New folder, Add person and the sharing dialog's name fell back to the old square box.
The default text field is now the pill itself, at the old rule's specificity, so a field either has its own rule or is
the pill. Scoping more selectors under `.content` was the alternative, rejected because the next field outside it would
be square again. The note menu's dropdowns, the Share folder dialog and the Known voices rows were redrawn to match
(KNEG-549).

Every open dropdown list in the app was Windows' own, not only the settings ones. Chromium draws the list in the page only
when `appearance: base-select` is on the `::picker(select)` as well as the select, and the stylesheet set only the
select. The settings dropdowns also turned it off to paint their chevron as a background. With both fixed, lists are
the app's menu card. Two behaviours follow. A dropdown is now as wide as its current choice, not its longest option.
And an open list's Escape reaches the page, so the note menu and the speaker form, which closed on any Escape, now ask
`lib/openList.ts` first and leave themselves open.

The title bar's "Search notes and meetings" was clipped in the g by the search field's clear button, which keeps its
20px while hidden; it's now out of the layout while the field is empty. The Settings sheet's scrollbar is in the entry of
2026-11-05.

Checked in the real window on a throwaway profile (the open list, the search text, the sheet's scrollbar, and the same
field measurements as the browser), and against fixtures in headless Edge: every field before and after, a real pick
through the note menu's list, and Escape. Dark, 720×520 and the import side of sharing with a real file weren't looked
at. The inconsistencies the sweep found between fields that were already pills are KNEG-550.

---

## 2026-11-10 - Checksums, transcript header, notices and immutable model files

KNEG-536, KNEG-515 and KNEG-533 are implemented and locally validated; KNEG-532
switches the four speech models and segmentation to verified publisher commits.
The embedding model keeps its original verified URL because a matching publisher
mirror has not been established. See [the validation record](KNEG_FOUR_FIXES_VALIDATION.md)
for automated checks, real download/inference evidence, installer resource evidence,
and remaining platform/release limits.


## 2026-11-09 — k2-fsa replaced the Parakeet TDT archive, and it's re-pinned to the new upload

The weekly pin check failed on 2026-11-09 after passing on 2026-11-02. `parakeet-tdt-0.6b-v3` hashed to `1495e91b…`
against a committed `5793d0fd…`, and was 487,211,443 bytes against 487,170,055. The other 16 models matched.
sherpa-onnx's maintainer re-uploaded the archive under the same name on 2026-11-07 at 05:50 UTC, minutes after merging a
pull request that adds model cards to the Parakeet packages (#4167). The package was rebuilt, not just given a README:
its Hugging Face mirror changed in the same minute, with a 98 KB larger int8 encoder and different decoder and joiner
bytes. Until the re-pin, every new install of the model failed at the integrity check. That is the failure KNEG-112
accepted on 2026-08-31, and the check caught it within two days, as designed.

It's re-pinned to the new upload rather than left failing, because the old bytes aren't served anywhere this app can
download as one archive. The new digest is the weekly `--verify`'s own hash, from GitHub's runner, and matches GitHub's
stated digest; the size is GitHub's stated size. Those bytes haven't been through this machine and the new weights
haven't transcribed anything here, though `BENCH_CHECK.md` says the old ones never did either. The alternative KNEG-112
turned down, pinning the publisher's Hugging Face mirror at a commit, is now KNEG-532, because upstream is re-exporting
Parakeet packages this month and another swap is likely (KNEG-531).

---

## 2026-11-05 — The editor's add and drag icons disappeared when pointed at

The owner saw the note editor's add and drag icons almost vanish on hover, with the highlight off to one side of them.
Both came from our own styling. `4efc92a` narrowed each box to 20px to fit the sheet's 44px margin but left Crepe's 24px
icons, so they sat 4px right of the box's centre. The icons read `--faint` and the hover `--control`, which on the white
sheet is `#e4e4e4` on `#e5e5e5`, 1.01:1.

Each icon is now centred, and is the text colour at 50% on a `--wash` hover: 4:1 at rest and 3.87:1 on the hover in
light, 4.73:1 and 4.32:1 in dark. The icons still run 2px past each side of their boxes, so they leave the pointer to the
box; otherwise the highlight shows with the pointer outside it. A darker icon would have been grey on grey on the pressed
Add's `--band` fill, so that state takes `--band-ink`. The two variables change on the handle only, because Crepe's
toolbar, link tooltip, table and image icons read them too.

Measured by `tools/visual-check/editor-handles.mjs`, against fixtures in headless Edge and **not the real window**. With
the old rules injected, the same measurements read a 4px offset and 1.01:1. Dragging a block wasn't exercised.

---

## 2026-11-05 — One slim scrollbar, with no arrows

The owner pointed out the note sheet's scrollbar looking outside the sheet. It wasn't, strictly: the sheet is the
scroller, so Windows drew its bar in the last 15px, hard against the edge, with its arrows out past the curve of the
40px corners. Every scroller in the app now draws a 6px rounded handle, 5px inside the edge, with no arrows, and the
note sheet's and the Settings sheet's stop 32px short of their corners. The note and the transcript still scroll
separately; moving the scrolling to an inner element was the alternative, rejected because it keeps the arrows and
touches code the follow-along scrolling may rely on. Hiding the bar altogether would lose dragging and any sense of the
note's length.

It's `::-webkit-scrollbar` and not the standard properties, because setting `scrollbar-color` or `scrollbar-width`
makes Chromium ignore those pseudo-elements, so both are gone. One survived until 2026-11-10: `scrollbar-width: thin`
on the Settings sheet's own rule, so the sheet kept Windows' bar, arrows and all, until the owner saw it in the real
window. It was removed then and checked there (KNEG-520). Forced colors still get the system's own bar. The notes
list keeps a 10px track, since its 290 of content has only that much gutter beside it. Each track is 16px against
Windows' 15px, so pages lose 1px per gutter.

Measured by `tools/visual-check/scrollbars.mjs`, the one check that runs without `--hide-scrollbars`, finding the handle
in the screenshot's pixels, against fixtures in headless Edge. That's the same engine as WebView2, but **not the real
window**. These pseudo-elements are also supported by WebKit, which the macOS and Linux builds use, and that hasn't been
looked at.

---

## 2026-11-05 — The recording window's second edge was Windows' own

The owner saw two edges on the recording window, one very curved and one slightly rounded. The very curved one is the
card's own 32px corner. The other is a native frame: Tauri leaves `shadow` on unless told otherwise, and its docs say
that gives an undecorated window a 1px border and, on Windows 11, rounded corners, outlining the whole transparent
window behind the card. The overlay and the languages window had already turned it off; the meeting and update windows
never had. Fixtures couldn't show this, because a fixture has no native frame, and `floating-windows.mjs` says as much.

Both windows now build with `.shadow(false)`. Read from the real windows with Win32 calls, before and after: the
meeting window went from 408x111 around 392x102 of content to exactly 392x102, and the update card from 408x113 to
392x104. Windows' drop shadow goes with the border, which leaves the card's own hairline as its edge.

Resizing changes with it. With the frame, the sides and bottom were grabbed on an invisible band outside the card and
only the top inside it. Without it, Tauri's resize child covers a band 4px wide inside all four edges at 100% scale,
measured from its window region. That's a narrower target than before, and it sits inside the panel's padding, so it
covers no control. **Not checked by hand:** how the window looks now, since it's excluded from screen capture and
can't be screenshotted, and whether dragging each edge still resizes it. The region says where the band is, not that a
drag works.

---

## 2026-11-05 — Content starts just under the title bar

At the owner's request, the space between the title bar and a screen's content is much smaller than the boards draw
it, which overrules them on this. What a screen leads with starts 6px below the bar, down from 18 (28 on Notes), and
a title starts 10px below the row above it, down from 34-44. 6 and no less, because a button's focus ring reaches 5
and the scroller would clip it. Below the bar at 1280x800, titles move from 112 to 70 on Dictation, 108 to 70 on
Meetings, 101 to 79 on Notes and 130 to 84 on a settings screen. Measured in headless Edge against fixtures, not in
the real window. The Import page and the live meeting view take the same rules but weren't measured or viewed.

---

## 2026-11-05 — A model chosen for meetings on the local windowed provider

Asked for by the owner: choosing `Local windowed model` under Settings > Meetings should also let them choose
which model. Until now a meeting took whatever the one whisper server had loaded, otherwise the model last chosen
for dictation, otherwise the first installed. That is now `Automatic`, and it stays the default, unchanged.
`meetings.localModel` holds a choice, and never touches `transcription.localModel`.

**One server, so the meeting borrows it.** A second whisper server for meetings was the alternative, rejected for
now: another process with its own pid record and memory, for a choice that only matters while a meeting runs.
Instead `MeetingServer` loads the chosen model at Start as an ordinary change, and a `ModelLoan` held until the note
is saved loads dictation's model again when dropped, on every way a meeting ends, a Start that fails included. Three
things follow, and the screen says the first:

- While the loan is held, dictation on a local Whisper model is transcribed by the meeting's model. Its history row
  names that model, so it is at least not hidden.
- A chosen model that isn't the one loaded is refused at Start while a dictation or an import is using the server, in
  the usual "Not now" words, rather than stopping the server under them (KNEG-414). An import can hold it for a long
  time, and the way round is Automatic or another provider. Starting on whatever was loaded instead would be a
  transcript from a model nobody chose.
- The give-back asks again every two seconds for up to five minutes, because nothing may wait on the write side of
  `ServerUsers`. A dictation left waiting past that gets the meeting's model until the next change or relaunch, and
  the log says so.

**The chosen model makes the note too.** The whole-recording pass normally uses dictation's engine, so a Parakeet
model selected for dictation would have made the note from a meeting where somebody had just picked a Whisper model.
With a choice it now uses that model. `Automatic` still follows dictation, and its sentence says so when Parakeet is
selected. Recovering an interrupted recording stays `Automatic`: the meeting it came from may not have been on this
provider at all.

Measured: `native_a_meeting_model_replaces_dictations_and_gives_it_back`, an `#[ignore]`d test against the real
server with the installed `base` and `tiny`, on an isolated pid record and an in-memory database. `tiny` replaces
`base` and answers a request, a dictation in flight holds the give-back off, and then `base` is back under a new
process with `transcription.localModel` untouched. It does not read the text it gets back, so it says nothing about
quality. The row is measured by `tools/visual-check/meeting-local-model.mjs` against fixtures. **Not exercised:** a
real meeting from the real window with a chosen model, so `start_live`, the live windows and the saved note have only
been reached through their parts. Nor how long a large model takes to load at Start, which is time the person waits
before recording begins.

The owner then asked to pick it on the Meetings page too, as Dictation's chip does. The transcription chip's menu now
lists the installed models under their own heading, with the provider's own row meaning Automatic, and pressing a model
sets both it and the provider. A second chip was the alternative, rejected: Dictation has one chip for this, and
Meetings already fills three rows at the smallest window. A cloud provider leaves the model saved, so going to the
cloud and back keeps it. The chip names the model, including as a statement while a meeting runs. Measured against
fixtures by the same script, whose fixtures store the settings and start nothing.

---

## 2026-11-04 — The owner's frog replaces the dot mark

At the owner's request, the frog in a cowboy hat replaces the sixteen-dot diamond the boards draw, in the title
bar and on the Settings sheet (KNEG-516). `assets/knegis-frog.png` is made from their `KnegisfrogThinBlack.png`,
which isn't in the repo: an alpha mask trimmed to its ink, drawn over the text colour so it follows the theme. Its
lines are thickened by 4 source pixels on each side, because at this size on a 100% display the original came out
faint. They chose 40px after trying 44. It's taller than the controls, so its slot stays 36 high and it overflows
evenly: the pills don't move and the bar stays 56 high. The app icon, tray and installer still show the old mark.
Measured in headless Edge against dev fixtures, not in the real window; the owner approved how it looks.

---

## 2026-11-04 — Speaker labels chosen from Meetings, and the form that names a speaker

**Speaker labels on Meetings (KNEG-513).** The owner asked to pick them on the Meetings tab, where only
Settings > Meetings had a switch. A chip beside Summary writes the same `meetings.diarize`, so it is one setting
that stays on for later meetings. A choice per meeting would need Rust to keep it with each meeting. With the
models or runtime missing, the chip is a link reading "needs setup", even where the setting is on, because a
note saved then says the labels couldn't run. While it's on, the card gives short forms of the two measured
caveats, and Settings > Meetings keeps them in full. While a meeting runs or finishes the chip only states
what's on: Rust reads the setting while saving, so a press might not reach that meeting. `chip-menus` check 8
now allows three rows of chips on Meetings at 720x520, since seven chips wrap to three while Summary and Speaker
labels both say needs setup. Nothing overflows. Checked with unit tests and `meeting-speaker-labels.mjs` in
headless Edge against dev fixtures, not in the real window.

**The form that names a speaker (KNEG-514).** It kept its old styling through the redesign, and its suggestions
were a native `<datalist>`, which CSS can't style. The boards don't draw it, and the owner liked the new languages
menu, so it follows that: a card with a pixel label, a pill field, the suggestions as pills that narrow as you
type, up to eight, and Iris Save on the right. A pill fills the field and saves nothing, as the native list did.
At the owner's request Remove name only shows when there is a name, and an unnamed speaker's field starts empty
with its label as the placeholder. Rust sends only the name to show, so "named" is worked out by comparing it
with the label Rust gives an unnamed speaker (`speaker_name`). If that label ever differs, the form treats it as
a name, which is how it behaved before. Checked with unit tests and `speaker-rename-form.mjs` in headless Edge
against dev fixtures, in both schemes and at 720x520, not in the real window. The suggestions came from fixtures.

**Seen while checking it (KNEG-515).** At 720x520, on a note's Transcript tab, the notes list toggle sits on the
"transcript" label. One render, not measured. The toggle moved in KNEG-509, which is believed to be why, not traced.

---

## 2026-11-04 — The app rebuilt to the approved design, screen by screen

Branch `design/artifact-parity`, from `dev` at `9a3e660`, merged to `dev` and pushed at `43e0af8`. The owner said the app
didn't entirely look like the canvas they had approved. Reading all 24 boards against the code showed
why: the colours, fonts, pills and copy matched, and the layouts didn't. `07f1b24` had reskinned the
old list panels and settings rows rather than building what the boards draw.

**What was done.** `tools/visual-check/design-compare.mjs` renders a board beside the fixture screen it
draws. Each screen was then built from its board and checked against that pair: the title bar and
Dictation first, stopping for the owner to look, then Meetings, Notes, Import, the Settings sheet,
twelve settings and developer screens, and the floating windows. Behaviour was meant to stay put:
this pass changes where things are and how they look.

**The owner's rulings of 2026-11-04.** The design overrules four earlier decisions: Iris switches where
the boards draw them (KNEG-331), mint for OK states, navy pixel section labels, and the Settings sheet
of picture tiles labelled Meetings, CLI and MCP. Picture tiles breathe and drift at rest; titles and
buttons hold still unless recording or busy. The window opens at 1280x800, and the minimum stays 720x520.

**Where the app won't draw what the board shows, because it never read it.** "Microphone · Ready" is
"Dictation" or "Meeting" with "Ready", since readiness never tests a microphone. A calendar card has no
failure dot, because only a flat error list exists. The sheet's meeting tile says "rec" with no time, and
its calendar tile shows today's date. Off, Local API shows `127.0.0.1` alone, with no port to show. MCP's
wires and the Diagnostics bars only move while what they stand for is up.

**Where it differs on purpose.**
- The title bar stays fixed, and Notes keeps separate scrolling for the note and the transcript. It stays
  56 high, with its controls 10px from its top and bottom rather than the board's 20 from the top and none
  below, because the owner saw them sitting low once a page scrolled up under the bar.
- The two measured speaker-label caveats stay in view; the board folds them.
- One left/right box on the dictation card applies to recording any action's shortcut. Each recorder had
  its own, and the board draws one.
- Model rows keep a Details chip the board doesn't draw, for the engine, the id and how a download is
  checked.
- Company account cards hold every field they need in the board's narrow cards, so long placeholders cut
  off, with the whole text in a tooltip.
- Vocabulary's Add is faded until something is typed, because it stays disabled until then.
- The floating windows have no frost: each is transparent and the size of its card, so there is nothing
  to blur and no room for a shadow. The board draws no language arrow. It stays the pill's far end, as it
  was before this pass, at the owner's ruling: 24 by 32, from 16 by 28.
- The update card's address can be selected but isn't a link: nothing in the app opens a URL, and a link
  would navigate that window away.

**A trade-off the owner should know about.** At 720x520 Dictation and Meetings stack and the page scrolls,
so Start and Stop are below the fold: Stop and save at y 673, Meetings' Start at 685, Dictation's Start at
1009. The approved plan chose this, removing the rule that shrank the hero to fit. At 1000x720 Meetings'
Start straddles the fold (701-753). At the default 1280x800 everything measured is in view.

**Two regressions of mine, found and fixed on the branch.** The sheet commit deleted the rule that keeps a
title focused from code from drawing a ring. The Notes commit made the title a textarea while focus after
creating a note still looked for an `input`.

**A third, which the owner found after the push.** Hovering the floating microphone showed its left side cut
off. `persistent_overlay.rs` clips that window to a rectangle for painting as well as hit testing, and
`cfd8995` changed what styles.css draws without changing the rectangle: 8px of the 68px pill were cut on the
left, the 92px recording pill on both sides, and the language arrow, which I had moved under the pill, was
outside it altogether, so it could be neither seen nor clicked. The rectangle now covers the pill at its
widest, and clicks on the transparent space around it still pass through. Seeing the arrow under the pill, the
owner ruled that it goes back inside, and that the new languages window stays. With nothing clickable below the
pill, the window's taskbar overlap stays 24 lying flat; upright it goes from 4 to 2, because the recording pill
reaches 94. The languages window had grown to 272 without moving and would have covered the top 16px of the
pill, so it now clears the pill above and below. `floating-windows.mjs` now compares what is drawn with that
rectangle and checks the arrow is inside the pill. Its first version failed against the old rectangle.

**The visual checks had been failing since `07f1b24`,** not because of this branch: nearly all still waited
for `nav.rail`. They now use the title bar and the sheet, and `shell-title-bar.mjs` replaces
`shell-rail.mjs`. 22 browser scripts pass against fixtures. `notes-smoke`, `summary-smoke`, `win32` and
`app-windows` weren't run. `level-meters` check 3 and `chip-menus` check 8 now hold those pages to the
window's width at 720x520, not its height, for the reason above.

**Evidence.** In headless Edge against dev fixtures: pairs against every board at 1280 wide, a sweep of every
screen at 1000x720 and 720x520 with no sideways overflow and one `h1` each, and dark at 1280x800 for
legibility only, since no board is dark. With reduced motion nothing endless runs. In the real window on a
throwaway profile (`target/real-window`): 1280x800; all three faces load; the meeting window 392x102 and the
update window 392x104, both painting no ground of their own; the floating microphone 96x96 without taking
focus, opening to its pill; the languages window 280x272 with Done inside it. The arrow was reached over CDP,
which goes round the window's clip, so that run said nothing about reaching it by mouse, and in fact it couldn't
be. After the fix, `GetWindowRgn` on the real window reads one rectangle, 2,32 to 94,64, and `WindowFromPoint`
hits the window across the pill and on the arrow, and passes through at four points around it. That is Windows'
hit test, not a click: a mouse click on the arrow and the languages window's new position have not been tried,
and the microphone wasn't at the bottom of the screen, so the 24px overlap was only read in a unit test.

**Idle cost, real window, whole process tree, 30 s, % of one core of 16 logical processors.** Dictation
focused 6.6, Meetings focused 13.9, the Settings sheet open 24.2, hidden in the tray 1.1. Dictation partway
through this work was measured at 14.2 focused and 17.1 hidden, and at 7.1 and 0.5 once tiles stepped and
paused with the window. Focus was emulated over CDP so the run didn't take the owner's keyboard. Hidden read
1.1 here and 0.5 earlier, on one run each, so that difference isn't a finding.

**Not verified.** Nobody has physically dragged a window on this build. The meeting offer, finishing card,
recording panel and update card have not been seen in their real windows: they were measured to fit in
headless Edge at the same sizes, and the windows' sizes and transparency were read in the real ones, but a
throwaway profile has no provider to start a meeting and no release to offer. An OS screenshot can't check
them either, because they are excluded from screen capture. Their look on a real desktop is believed, not
seen.

**One thing not explained.** During a real-window run the main window once read "Record a meeting" shortly
after launch, and later "Import audio or video" after closing to the tray. Left alone on a fresh launch, with
every click logged, it stayed on Dictation, and closing changed nothing. That run's window was visible on the
owner's desktop, so a person's clicks are the likely cause, but that is believed, not shown.

**Still open from the earlier design audit:** `--dusk-text` contrast, and field edges under 3:1, which the
boards' borderless fields go against (both fixed on 2026-12-05 at the owner's choice, KNEG-511; see that entry). Focus rings stayed on all fields then; they came off the fields
that are typed in on 2026-11-22 (see that entry). The palette still uses oem.care's exact
values, and that remains a blocker before any public release.

---

## 2026-11-02 — KNEG-484 closed, four rulings, KNEG-90, KNEG-498 and KNEG-499

Branch `fix/kneg-498-499`, from `dev` at `f02829f`. Everything below was measured by instrument in
disposable profiles, or read from code where it says so. The owner saw none of it.

**KNEG-484 closed on the uninstall, at the owner's ruling.** The 2026-09-19 build is gone from
`C:\Program Files`. The owner's own `tauri:dev` on the guarded code hasn't happened: the real profile
was last written on 2026-10-02, so its first run will also migrate the database. The two firewall
rules stay, also the owner's choice, and three kept worktrees predate the guard.

**Rulings.** KNEG-455 item 7 stands, KNEG-87 is declined at no priority, KNEG-299 is met by what
exists, and the owner reports no Deepgram key on this machine, which settles KNEG-53 against KNEG-56.

**KNEG-90: a real OpenWhispr database was on this machine all along.** The issue said the project had
none. The run used a byte-identical copy, so the originals were never opened, and `state.rs` gives a
`KW_AUTOMATION_PROFILE` instance an in-memory credential store, so nothing could reach Credential
Manager. Results are in `BENCH_CHECK.md`, chunk G item 3. Two things worth keeping:

- **"Never written to" is not quite true of a WAL source.** A read-only open rewrote 7 bytes of the
  `-shm`, in the wal-index header. A plain `node:sqlite` read-only open changed the same 7 bytes, so
  this is believed to be SQLite rather than the importer. The main file and the WAL were unchanged.
  This, and the report naming no table outside the copy plan, are KNEG-507.
- **The credential half tested nothing.** The source's two token tables were empty. Relocation is
  still proven only by the unit test with synthetic tokens.

**KNEG-498: `confirm: true` on the two permanent MCP deletes.** The new tests failed first, with a
one-call delete actually going through. The field makes the step explicit in the call and the schema;
it isn't authorisation, since an agent talked into a delete can send it too. `destructiveHint: true`
and `readOnlyHint: false` match the MCP defaults, so the unannotated tools read the same to a client
that honours them.

**KNEG-499: a per-start key for `llama-server`, and `--no-slots`.** Measured on the pinned b9763 before
any code changed, because the design depended on it:

- With no flags, chat answers 200 with no key and the server reflects any `Origin`, on the preflight
  too. That half of the issue was true.
- `/slots` answered 200 and did **not** contain a synthetic prompt after a completed request. The
  issue's worry about a cached transcript there did not reproduce on this build. One short prompt
  measures that case and no other.
- With `LLAMA_API_KEY` set, `/health` stays open, which is the one thing that could have broken every
  start, since `HttpHealth` sends no key. Chat and `/props` answer 401 without the key. `/v1/models`
  stays open. `/slots` answers 501 under `--no-slots`.
- **Stderr carries the key's last 4 of 64 characters** (`api_keys: ****xxxx`), and a stderr tail can
  reach logs and the screen. That was judged not to be the key; `NETWORK_BOUNDARY.md` records it.

The key travels in the child's environment rather than `--api-key`, which the process list would show.
`process::start_with_env` is additive because `Launch` has about 20 literals and derives `Debug`.
Port and key sit together in `LocalEndpoint`, so a reader can't pair one start's port with another's
key. A 401 in cleanup would be silent (the raw transcript and a warning), so
`dictation_cleanup_sends_the_running_servers_key` checks the wiring through the real adapter. The
header test failed with the key removed.

The real checks, in a throwaway profile with sidecars and models junctioned in: real cleanup through
Qwen2.5 1.5B; from another process, chat and `/slots` answer 401; the process list shows `--no-slots`
and no key; the 209 files in those two trees had the same paths, sizes and write times afterwards.

**One summary failed first, and the reason matters.** The first synthetic meeting ended with "The model
did not return a valid structured summary". A rejected key would have read "rejected the request (HTTP
401)", and this message comes from `Summary::parse`, after a successful reply, so the key was accepted.
That is the limit KNEG-278 records for this small model. The next, shorter meeting succeeded. This
says the key works on the summary route; it says nothing about summary quality.

**Not done.** whisper-server has no key option (`--help`), and the streaming server stays unauthenticated.
A process with debug rights under the same account can read the child's environment. `NetworkPolicy::new`
sets no `no_proxy`, so `HTTP_PROXY` without `NO_PROXY` may send the Bearer to that proxy, the same route
transcripts already take. That last one is read from code and not run.

---

## 2026-10-24 — KNEG-455 items 6, 8 and 9, KNEG-489 and KNEG-486

Branch `fix/kneg-455-489-486`, from `dev` at `1fd78fd`. Before anything changed, the six transcript
probes were run on `1fd78fd` for a baseline, and all passed: transcript-column 17/17, three-issues
28/28, transcript-follow-rename 4/4, and transcript-search, word-highlight and note-playback 5/5.

**Item 9: the transcript panel's effects no longer depend on where they are declared**
(`9b72d31`).
- `TranscriptPanel` went from 653 lines to 347, plus `lib/useReveal`, `lib/useTranscriptFind` and
  `lib/useFollow`.
- Two orderings were removed outright, not moved:
  - the shared `latest` ref is per hook, synced in an insertion effect (`lib/useLatest`), which
    runs before every layout effect wherever it is declared;
  - the Follow effect keeps its own previous `visible` instead of reading one the next effect
    wrote.
- What still depends on order is kept inside one hook and commented: the reveal queue, now a pure
  `RevealQueue`, and Follow's two layout effects.
- The panel calls the hooks reveal, then Find, then Follow. In a commit where Find and Follow both
  reveal a line, Follow's lands last, as before.

That leaves one race, **believed, not reproduced**. A new query's matches and a playing-line change
can land in the same commit. Follow's reveal can then override the match's, because Follow sees
Find's release of it only a render later. It was kept as it was.

Three probe checks now cover behaviour nothing covered:
- claim 18: the Transcript tab brings back the paused line;
- claim 19: closing a section below the playing line moves the column and leaves Follow on;
- three-issues: after the width changes, a wheel over the other layout's scroller turns Follow
  off.

Claims 18 and 19 were shown to fail with the behaviour they guard removed.

**Item 6: a glide the browser stops short is finished** (`9268d5f`). Claim 20 reproduced it on the
untouched code, in both schemes:
- a real space typed 80 ms into a Find step's glide stopped it with line 45 still far below;
- the same stopped the Follow chip's recentre at scrollTop 115.

The belief on record, Chromium's caret reveal, did not survive tracing. With every
`scrollIntoView`, `scrollTo`, `scrollBy`, `focus` and `scrollTop` assignment logged, the reveal was
the only call. A glide set off by script, outside any key, went on through a typed space, a Shift,
an inserted space and a zero-delta `scrollTo`. A glide set off from a key handler was stopped by
the next key. What in the browser stops it is not traced. The finding that decided the fix is that
a glide stopped short gets no `scrollend`. So `useReveal` watches each glide a frame at a time
(`GlideWatch`). Once the scroller holds still, it brings the line into the band at once if it is
not there. The person's own input ends the watch.

Claim 20 then passed three runs of three. Claim 3 had failed once in four runs before the fix:
the column was left at scrollTop 0 after a chip press and a Play press close together. It passed
all three after. That fits a glide stopped short, but it was not traced.

**Item 8: the mini card is a control, not a scroll handle** (`0bfbf68`). Claim 21 measured it with
real dispatched touches. `Input.synthesizeScrollGesture`'s touch source scrolls nothing in headless
Edge, not even the transcript itself. The issue predicted the transcript moving with Follow still
on. What happened was a drag on the card scrolling the transcript under it by about 175 px, *and*
Follow turning off: since KNEG-454, any scroll that isn't the app's releases Follow. So the defect
left was the card moving the transcript beneath it. `touch-action: none` on `.note-mini-player`, and
its padding counted as the card, fix it. The scrubber still seeks by touch, and a drag on the lines
still scrolls and lets go. Not measured on a real touchscreen.

**KNEG-489** (`156a54b`). The loopback rule is now `require_loopback`, unit-tested without a socket.
The integration test that binds 0.0.0.0 is ignored on Windows only. It still runs on Linux and
macOS in the full matrix. The firewall count for `api-*.exe` stayed at 116 after a run of this
worktree's fresh test binary, which has no rule. Removing the 116 needs admin and is the owner's.

**KNEG-486** (`bc5d343`). The vendored cpal's `u32::max_value()` is now `u32::MAX`, and clippy 1.99
on the workspace prints no warning. Vite's limit is 1500 kB, with the reason in `vite.config.ts`,
as the owner chose. The bundle is 1,277.63 kB.

---

## 2026-10-23 (later) — KNEG-488, 490 and 485: three of the sweep's findings, fixed

Branch `fix/kneg-488-490-485`, from `dev` at `e043748`.

**KNEG-488: the player is rendered once and moved, not mounted in each slot.** Each of its three
slots rendered `{player}` under its own parent, so every move mounted a new `RecordingPlayer`
with a fresh `<audio>`, and a handoff (`position`/`resume`) restarted it. A narrow window got its
second slot in `96a0a01` (KNEG-455), which is when Replay ↔ Notes started to cut playback there,
and when the native `notes-smoke` started failing. Now `NoteWorkspace` renders the player through
a portal into one host element, and the slot on screen appends that element. A media element
moved within a task keeps playing, so the handoff is gone, and `position`/`resume` with it.

`note-playback.mjs` tags the element, and now requires it to survive every move. Its new check 5
is the narrow Replay ↔ Notes switch, and it failed before the change (49 of 50 samples on another
element). After it, all five checks passed, as did the native `notes-smoke` as written and the
transcript-column, three-issues, word-highlight, follow/rename and search probes.

**KNEG-490: a portal without GlobalShortcuts is one to fall back from.** The hosted runner's
session bus activated a real `xdg-desktop-portal` once the test's fake released the name. That
portal answers the `version` read with `org.freedesktop.DBus.Error.InvalidArgs` ("No such
interface"), which `can_fallback` did not list. So the test was right: on any desktop with that
portal and no backend, the app rejected every shortcut instead of using the plugin. That was
measured in WSL against a GDBus service, GDBus being the library `xdg-desktop-portal` uses. The
repository's `portal_bus_tests`, compiled from its own source in a harness that avoids the ALSA
headers, failed exactly as CI did on a bus that could activate that service. With the fix, it
passed there and on a bare bus. The fix classifies only the `version` read: `InvalidArgs`,
`UnknownInterface` and `UnknownProperty` there are `PortalError::NoInterface`, which falls back.
Message text is not matched, because GLib translates it.

**KNEG-485, the readiness half.** `sherpa_status` now reports `streamBindsLoopback`, from the
guard's own `--help` check. It is cached per installed server (path, length, mtime); the guard
itself still asks before every start. Meetings reads it: with local streaming chosen and the
answer `false`, it is Needs setup, "The streaming server for live meetings can't be limited to
this computer.", with "Choose another provider", which opens the provider menu, and Start held.
That was measured natively against the installed v1.13.4, with the owner's sidecars and models
junctioned into a disposable profile. Both trees measured identical before and after. Restoring
local streaming itself, a server that takes a bind address, is still KNEG-485's other half.

---

## 2026-10-23 — a Linear sweep, and a loopback guard that never reached `dev`

Branch `sweep/2026-10-23-low-input`, from `origin/main` at `db3c1c1`. This is a reconciliation of
the 72 open issues against git, CI and the validation ledgers. The per-issue record is
`LINEAR_LOW_INPUT_SWEEP_2026_10_23.md`. No product code changed. Two findings belong here, because
both are the kind this log exists for.

**The streaming server's loopback guard was on `main` only.** `5c8f6aa` (merged by PR #31,
2026-09-05; `dc4f19f` is an unmerged twin on another branch) made `sherpa_stream.rs` pass
`--host=127.0.0.1` and refuse a server whose `--help` offers no host option. Every later Dev PR
merged `dev` into `main`, never the reverse. So `main` held 27 commits that `dev` lacked: 26 merges
and the guard, which was the whole difference in tree.

Measured today, the pinned v1.13.4 has no host option. Started with `dev`'s arguments, it listened
on `0.0.0.0`. The Windows Firewall rule for it is an inbound Allow, so local-streaming meetings on
`dev`, and on the 2026-09-19 installed build, exposed an unauthenticated WebSocket service to the
network the machine was on. The fix is the fast-forward, not a third copy of the commit.

Its cost is real: with the pinned server, local-streaming meetings now refuse to start, and
readiness still says Ready. Restoring them needs a server that takes a bind address.
`NETWORK_BOUNDARY.md` § Loopback is not egress now says which sidecars take a host argument, and
that `kw_sidecar::port` only chooses the port.

The exposure is KNEG-484 (Urgent), and restoring local streaming is KNEG-485.

The lesson is about branch flow, not the guard. A fix merged straight into `main` has no route back
to `dev` in this repository's flow. A security fix landing on `main` needs `main` merged into `dev`
the same day.

**The native `notes-smoke` has not passed since the transcript-column redesign.** Its first tab
switch asserts that playback carries on. Measured over CDP, the `<audio>` in the mini player after
the switch starts from nothing (`readyState` 0, `currentTime` 0). It is a newly mounted element,
not the old one moved; that was found the same day (entry above). Within 600 ms it is playing
again, near its old position. Every other group passes. This was the first native run of either
smoke since KNEG-448, which is what KNEG-378 item 49 was waiting for. It is KNEG-488.

**The first full dispatch since 2026-09-15 was red on one Linux step** (run 39964300965). The portal
private-bus regression's "absent portal" case was not absent on the hosted runner: after the fake
portal released its name, D-Bus activated the runner's real `xdg-desktop-portal`, which answered
without a GlobalShortcuts backend. Either the test needs a bus with no activatable services, or the
app needs to fall back when the portal is present but the interface is missing. That is KNEG-490.
Everything else in the matrix was green on rustc 1.99.1.

---

## 2026-10-12 — KNEG-448: transcript column (M6)

Branch `transcript-m6`, from `dev` at 802b458: the transcript column beside a note, and the
Transcript tab below 1280px, redrawn as the M6 mockup the owner picked on 2026-10-11, with his
four answers of that day (time-block sections, a click plays from the line, Follow lets go when
the person scrolls, Find within this transcript). The AI-named topic sections the mockup draws
did not land in this round: they are KNEG-449, as the owner answered on 2026-10-11. Frontend
only: no Rust change and no migration, so nothing here adds to the profile lockout. Tasks 1 to
9 were each reviewed as they landed (2 and 3 together), and the reviews of 8 and 9 each took one
fix round.

**What landed.** Pure helpers first, each with node tests: sections, turns and selection
(60f2315, `lib/transcriptLayout.ts`), find (61d7eeb, `lib/transcriptFind.ts`), skip and tick
arithmetic with a pause and a chevron-up icon (1d66dc8), and fixture note 106, an 11:30 meeting
with a 690 s recording, built to exercise the column (a2ea0d1). Then the floating player card
with −15/+15 and a tick per section (d564f18); sections, speaker turns and a sticky header
(2eac761); a press on a line plays from it, with the selection and the speaker moved to the card
(2d17044); Follow (aa64949, and 4506567: a search hit keeps its row in view, and a key meant for
the note leaves Follow on); and Find (1edd525, and 09a4ee2: the current match's fill no longer
spreads over the letters beside it). da2a9dd adds the 1,500-line performance claim and the full
check pass; the commit that adds this entry edits the docs, and the code comments the redesign
had made false, to match. 27dfcf2, first on the branch, is not KNEG-448: it moves a
capability-audit pin that 902e511 had left stale. The whole-branch review's fixes came last, in
one commit: the card's Clear moves focus to the Follow chip as it goes, rather than dropping it
to `<body>`; the lines' tab stop falls back to the line the player is at, not the playing line,
so it holds through gaps and pauses; time sections are groups, not region landmarks (in Edge's
accessibility tree note 106's page had five regions, three of them its sections, and now has
two; a two-hour meeting's thirteen sections had added thirteen more); a touch on the mini card no
longer lets go of Follow; and these docs say exactly when Clear is there and what the tab stop
holds. Claims 8 and 12 of `transcript-column.mjs` were extended for the first two and measured
false before the fix; the other two were measured by a probe run by hand, before and after,
with CDP in headless Edge, and are in no committed check.

**Rulings.** The run's ledger is git-ignored, so its rulings are kept here, one line each, with
what each costs if it is wrong. Each was read against the code as it is now.
- A section is 5 minutes of a transcript up to an hour, 10 up to three hours and 15 beyond
  (`blockSecondsFor`), titled by its range with `formatClock` ("1:00:00 – 1:10:00"); the last
  ends where the transcript does. If wrong: a long meeting has too many headers or too few.
- A transcript inside one block draws no section headers and the player no ticks. If wrong: a
  short meeting loses a "0:00 – 4:12" header it had no use for.
- A turn splits on a new speaker key (`speakerId`, else the name; ids and names never match each
  other), a section boundary, or a pause of 60 s or more after the last timed line's end; a timed
  line with no speaker is a turn of its own. If wrong: a turn reads as one speech across a pause
  or a heading, or one speaker's lines break into more heads than the owner wanted.
- An untimed line stays in the turn before it when it has no speaker or the same one; another
  speaker's starts that speaker's turn, timed "—" until a timed line joins it (Task 6's review,
  fixed in 2d17044). A leading untimed line starts a turn that a same-speaker timed line then
  joins. If wrong: an extra one-line turn for each untimed line by another speaker.
- A line press, or Enter or Space on a line, selects it alone and plays from its start to the end
  with Follow on; on a note without a recording it only selects. If wrong: the owner wanted a
  line to play only its own interval, as the old Play button did.
- A word press plays from the word to the end, so a selection being played no longer stops at
  its end. If wrong: a word inside a played selection should keep the selection's stop.
- Play selection needs two or more timed lines and stops at the last one's end. The card's Clear
  is there only while two or more lines are selected, and leaves focus on the Follow chip; a
  single selected line is deselected with Escape while focus is on a line, as any selection can
  be. Pressing the selected line plays it again rather than deselecting it. If wrong: a person
  expecting a click to toggle the selection finds it plays, and one selected line -- a search
  hit's, a summary reference's, a pressed line's -- has no way to clear it by pointer.
- A selected line is `--selected` and the playing line `--band-wash`, which wins over selected;
  hover is `--panel-hover`. If wrong: the light theme's `--selected` (#ebebef on #f8f8f9) is too
  faint to find a selection by.
- Follow lets go on the person's scroll inputs, playing or paused: a wheel (not within 400 ms of
  Follow turning on, for a touchpad's run-on), a touch move anywhere but on the player card (in
  the narrow layout the mini card is inside the scroller listened on), a press on the scrollbar,
  the arrow keys between lines, and a scrolling key in the transcript. If wrong: a person
  scrolling while paused finds Follow off when they press Play.
- A scrolling key with focus on `<body>` lets go only after a press in the transcript's scroller,
  since Chromium sends the key to the scroller pressed last (4506567, from Task 8's review). A
  key from a focused line or button inside it lets go too, except Space, which presses it. If
  wrong: a key for the note beside a wide transcript, after a press in the transcript, still
  lets go.
- Collapsing the section of the playing line turns Follow off; collapsing it while paused does
  not. If wrong: Follow reopens a section the person closed while paused, once Play is pressed.
- The chip is a toggle: pressed while Follow is on it turns it off; pressed while off it turns
  it on, and only that press forces a centre, of the line the player is at, in view or not. A
  line or word press, Play selection and a summary reference turn Follow on and centre only a
  line that is out of the band, so a pressed line does not move from under the pointer. If
  wrong: a line pressed near the band's edge stays there rather than coming to the middle.
- While Follow is on, the transcript coming on screen (the Transcript tab, a layout switch)
  brings back the line the player is at only when it is out of the band, two frames later once
  the card has its height, and not while a search hit or summary reference is being shown
  (4506567); with Follow off it moves nothing. If wrong: the owner wanted that line centred
  whenever the transcript comes on screen, in view or not.
- A search hit turns Follow off only while playing; a Find step does the same. A summary
  reference turns Follow on and plays its interval. If wrong: a search hit while paused leaves
  Follow on, so Play scrolls from the hit back to the player's line.
- Find matches substrings, case folded per code point with accents kept ("mote" never finds
  "möte"; "ß" is not "ss"), never overlapping. If wrong: a person typing without å, ä or ö finds
  nothing, as KNEG-405's search already chose.
- A new query starts from the match that was current, else the first match whose line reaches
  below the top of the band, else the first. If wrong: typing jumps somewhere the person did not
  expect, rather than to the first match.
- A move found by typing jumps; Enter, Shift+Enter, Previous and Next glide (smooth unless
  reduced motion). Every move centres its line, in view or not. If wrong: the typed jump reads
  as abrupt, and centring a line already in view moves the transcript needlessly.
- While Find has matches in a line, the line draws its text with them marked in place of its
  words, so the playing line's word highlight stops until Find closes or stops matching there.
  If wrong: the word being said is not lit while Find is open on it.
- The narrow mini card shows on the Transcript tab before anything has played, with its header
  and the chip; on Notes it waits for playback and has neither. If wrong: an empty card on the
  Transcript tab of a note nobody plays.
- In a wide window on Replay the column still follows, with no chip on screen: Replay's player
  has no header. If wrong: a wheel there turns Follow off with nothing to show it.
- The selection and Follow live in `NoteWorkspace` and survive a layout switch; Find, closed
  sections and an open rename live in the panel and do not. If wrong: see the open question on
  crossing 1280px below.
- The rename form opens between its turn's head and lines, and scrolls itself clear of the card.
  If wrong: none found; the form used to open above the whole transcript.
- The lines are one tab stop across them, plus one word of the line holding it when that line is
  drawn word by word (the first, until the arrow keys move along its words). The stop is held by
  the line focused last, else the selection's anchor, else the line the player is at
  (`lastStartedLine`, playing or paused, through the gaps between lines), else the first,
  passing over untimed lines and closed sections. Until the final review it fell back to the
  playing line, so while paused or in a gap it went to line 1, and moved there and back -- a
  redraw of the first section and turn -- at every gap. Collapsing the section holding it moves
  it to the nearest line after the section, or before when none follows, and focus to the
  toggle. If wrong: Tab back into the transcript lands somewhere the person did not leave.
- Selecting text in a line plays nothing: a click that ends a text selection reaching into the
  line is skipped, so a drag plays 0 times and a double-click once. If wrong: a person wanting
  to play by double-click gets the same single play.
- The narrow Transcript tab pulls the transcript out by 20px, not the plan's 12, so line text
  starts where the note title does (measured x=429 both). If wrong: hover fills reach 8px further
  than the plan drew.
- The player card is inset 12px from the column (padding box), 4px corners, `--bg` on `--panel`,
  and floats over the scrollbar's lowest ~90px, as the canvas draws it. The unplayed track is
  `.recording-scrubber::before`, so the ticks sit unbroken under the range. If wrong: the card
  hides the bottom of the column's scrollbar.
- The code never disables the range or the skip buttons, so they stay live after a recording
  fails to load. A CSS rule would hide the ticks under a disabled range, but it never applies
  today. Whether to disable them on error is an open question below. If wrong: a failed
  recording's controls go on taking presses that do nothing useful.
- Fixture note 106 has a 690 s recording, served as a WAV of that length (a soft beep each
  second), and is dated 2026-08-19 12:00, not the plan's 2026-08-12, so 105 stays the oldest and
  101 the newest. Its unnamed speaker is "Speaker 3" (`speaker_2`), as Rust's `rows()` names one.
  If wrong: a check that counts on note order or names would read another note.
- Process: Follow wiring moved into Task 8 and the card's speaker into Task 7, and the check's
  claims grew task by task (the plan's ids, not contiguous until claim 15). If wrong: a claim was
  checked one task later than ideal.
- Process: Tasks 2 and 3, two small pure modules, went to one implementer as two commits and one
  review. If wrong: one review covered two commits.
- Process: the gates' baseline was npm 401 and tools 197, not the plan's 396/197, since `dev`
  had moved (KNEG-420/422/423/424). No cost.
- Process: the stale capability pin was fixed as its own commit first (27dfcf2), since it failed
  the tools gate on `dev`. If wrong: a trivial conflict if `dev` fixes it the same way.

**Claim 15, measured** (`transcript-column.mjs`: added in da2a9dd, and in the fix round after
4811a88 started from line 61 so that Follow has to scroll, with the long-task observer guarded
and checked by a control). 1,500 rows injected in place of note 106's (13 sections, 600 turns,
150 lines with words), in headless Edge on Vite's development build, where React's StrictMode
renders twice. Line 61 (300 s), pressed from the column's top, sits at the band's foot, so line
62 starts below it: in every run Follow scrolled the column 387px inside the 6 s at 2x. Long
tasks while playing, over three runs in both schemes: none in four of the six, one of 56 ms, and
two of 54 and 53 ms, the longest 56 ms, under the 100 ms limit; the one of 56 ms came as line 62
started and Follow scrolled. A 120 ms task run on purpose after each window was seen every time,
so "none" means none. From the rows being handed back to the column's first frame: 0.17–0.44 s,
in two or three long tasks of up to 390 ms. One `timeupdate` within a line renders the
workspace, the player, its header and the panel, and none of the 13 sections, 600 turns or
1,500 lines; one across a line change also renders the sections' wrapper, 1 section, 1 or 2
turns and 2 lines. Both counts are read from React's fibers by the claim itself and reported,
not judged. Not measured: CPU, a production build, the real window. The same count, taken by a
probe run by hand on note 106 at the gap between lines 30 and 31 (5:52 to 6:00), for the final
review's tab-stop fix: before it, the `timeupdate` entering the gap rendered 2 sections, 2 turns
and 2 lines, and the one leaving it the same, as the stop went to line 1 and back; after it, 1,
1 and 1 entering, and 1 section, 2 turns and 2 lines leaving, as at any line change.

**Not verified headless; going to KNEG-378.**
- The real Tauri window with an hour-plus real meeting: CPU while playing, Follow with touchpad
  inertia and with a scrollbar drag (headless Edge hides scrollbars; macOS overlay scrollbars
  can't be told apart by `offsetX`, so a drag there may not let go), Find on å/ä/ö, both themes,
  in WebView2 and WKWebView.
- Renaming a speaker from a turn on a diarised note.
- The 1000×720 Transcript tab in the real window.
- A Narrator pass over the turn listboxes, the section groups and the Find count.
- The card covering the bottom ~90px of the column's scrollbar.
- `notes-smoke` and `summary-smoke`, which need the native app; their selectors are updated but
  neither has been run since. `summary-smoke` now finds the selected row in the note's
  transcript in either layout; it had looked under the visible tab panel, which holds the
  transcript only below 1280px (its default 1000x720 window is below it) since KNEG-377 moved
  the transcript into a column. Its Transcript-tab assertion still needs a window below 1280px.
- A touch on the mini card leaving Follow on: measured only by the hand-run probe, with CDP's
  touch emulation in headless Edge (a drag along the card's range left the chip pressed; a drag
  over the lines turned it off), not on a touchscreen and not by a committed check.
- `note-playback.mjs` check 4 failed once, in Task 6: in one run of four, the card's audio
  paused at 0.38 s, with readyState 4, before reaching its lead time. Every later run passed (4/4
  over Tasks 6 to 10, and again in the final review's fix pass). Not diagnosed.

**Open questions for the owner** (listed, not ruled):
- 41 Rename buttons and 3 section toggles on note 106 are tab stops, so getting past its
  transcript takes about 44 Tabs. One option: F2 on a line renames that turn's speaker, and the
  buttons leave the tab order.
- Should the range and the skip buttons be disabled when a recording fails to load? Today the
  code never disables them, so they stay live (+15 four times reads "1:00 / 0:00"), and the CSS
  rule that would hide the ticks under a disabled range never applies.
- Collapsing the current line's section while paused leaves Follow on, so Play opens it again.
  Ruled 2026-11-02: the owner keeps it (KNEG-455 closed).
- Tab focus, or a text-drag selection, doesn't release Follow: the focused control or the quote
  can be scrolled away at the next line change.
- Crossing 1280px drew the transcript afresh: Find closed and lost its query, closed sections
  opened again, and focus inside the transcript went to the selected tab. Fixed in `96a0a01`
  (KNEG-455): one transcript stays mounted across the width.
- A smooth glide (Enter, Previous or Next in Find, or Follow) could be cut short by a later
  keystroke in the find field, leaving the line outside the band. Reproduced and fixed on
  2026-10-24 (KNEG-455 item 6, `9268d5f`): such a glide stops with no `scrollend`, so `useReveal`
  watches each glide and finishes one stopped short. No app code scrolls then, and the caret
  reveal alone does not stop a glide; the browser's trigger is not traced. Typing itself jumps,
  so it is not cut.
- The find count's status region announces on every query change; what a screen reader says is
  for KNEG-378's Narrator pass.

**Pre-existing, not ours.** `note-meta.mjs` check 4 expects "live captions by Deepgram"; the
fixture has said "Deepgram Realtime" since 902e511 (KNEG-422/424). The same check and fixture
string are on `dev` (802b458), so it is expected to fail there too; it was not run on `dev`.

## 2026-10-08 — KNEG-422/424: durable recording intent and review follow-ups

- Deletion intent belongs to the exact attached recording and is written only after
  attachment. No prose-based backfill; exports do not copy local retention intent.
  Retry is explicit, refuses Trash and replacement attachments, and survives restart.
  Missing audio after a failed commit is cleanup needed, not a claim that audio was kept.
- A microphone check owns a Rust capture interlock across every meeting/dictation
  entry point. Its five-second listen has a ten-second command deadline and cooperative
  cancellation. A timeout does not release ownership before the capture thread exits;
  a driver stuck permanently inside open cannot be killed safely in-process.
- Settings reads use generations, language writes are serialized, and active speech
  installation snapshots use backend revisions so late events cannot revive completed jobs.
- Oversized imported people lists may shrink without adding/changing readable entries
  above 200. Unreadable imported entries remain preserved. Desktop People loads 50 at a
  time; existing full-list APIs retain their contract. Participant save success and
  subsequent refresh failure are separate states.
- An externally trashed/deleted selected note retains its mounted dirty draft and becomes
  read-only. Restore requires an explicit retained-draft save. Lightweight metadata polling
  leaves full-note loading and editor state intact.
- Unnamed offer/API starts, unreadable imported participants, and queued-summary invalidation
  are accepted existing limits. KNEG-421 lock contention is separate. Real hardware, ASR
  quality, macOS/Linux and hosted CI remain distinct from local fixture/native IPC evidence.
- The item-by-item disposition, commands and results are committed in
  [KNEG_422_424_VALIDATION.md](KNEG_422_424_VALIDATION.md).

## 2026-10-08 — twelve issues on one branch, two migrations, and the builds that will refuse the profile

Branch `twelve-issues`, from local `dev` at fd025b3: twelve issues, each reviewed as it landed,
then a whole-branch review. The owner's answers of 2026-10-07 settled KNEG-409, 370, 408, 401 and
362; the other seven were approved as their issues describe them.

**What landed.**
- **KNEG-412** (078878a): a playable fixture recording and the playback check; Meetings' Start
  asks for system audio only when it is available, as the call card does.
- **KNEG-418** (eb6a9ed): Stop recording anyway and Discard anyway when the meeting window doesn't
  answer the request to save its notes.
- **KNEG-365** (c3fb665): a meeting is named and filed before Start. Both live in the Rust session
  and a `.meeting.json` beside the WAV, so Stop from the meeting window and recovery keep them.
- **KNEG-409** (072328e, fede446, and the final fixes): Settings › Meetings can delete each
  recording once its note is saved with a whole transcript, and only after a full WAL checkpoint
  shows the note is on disk. The note's recording details say whether it was deleted, kept, or
  couldn't be deleted.
- **KNEG-371** (9fae57e): live sound-level meters for dictation, meetings and the overlay.
- **KNEG-364** (0c85eba): the microphone is chosen on Meetings, with a five-second test.
- **KNEG-370** (5d915cb, 18ba42b): cloud dictation uses Dictation's language chip; Mistral is told
  only the languages its docs list.
- **KNEG-330** (0445da2): one list of local speech models, with a language filter.
- **KNEG-368** (0acde7b): the meta row says where a note's transcript was made. Migration 0010.
- **KNEG-408** (6f076c8): the word being said is marked as a recording plays, from the word timings
  local Whisper already returns. No DTW.
- **KNEG-362** (de93a1a, 99108a5): people on a note's meta row, and a People list in the library.
- **KNEG-401** (b8402f5, 1bf994b): Trash, with Restore, Delete forever and Empty trash.
  Migration 0011.
- **Final fixes** (the commit that adds this entry): KNEG-409's kept and failed recordings said
  in the note, Trash's focus left where a person put it, the meeting window's error worded to
  match its caveat, the transcript check memoised on the playback path, and three sentences in
  `NOTES_WORKSPACE.md` that were each false on one path.

**The cost to old builds.** The mechanism is 0008's (the 2026-10-07 entry below).
`sqlx::migrate!` runs without `set_ignore_missing` (`crates/storage/src/lib.rs:164`), so a build
whose migrations stop short of what a profile has applied refuses to open it. sqlx raises
`VersionMissing(n)` for the first applied version it doesn't know, shown as "could not open the
database", before anything is written. Debug and release builds share the OS profile
(`data_dir()`, `crates/storage/src/paths.rs:45-67`) unless a **debug** build is given
`KW_AUTOMATION_PROFILE`; a release build ignores it. The first run of merged dev against the
owner's profile applies 0010 and 0011, and from then on:
- **`VersionMissing(10)`:** local `dev` at fd025b3, and `origin/dev` (1d78d07) until merged dev
  is pushed; the `codex/kneg-411-sharing` worktree (25d620f); this branch's 078878a to 0445da2,
  which have neither migration.
- **`VersionMissing(11)`:** this branch's 0acde7b to 99108a5, which have 0010 only.
- **Already refused, since 0008 at the latest:** `origin/main` (d870dae, up to 0007) and any
  installed release built from it; the `kneg-404` and `kneg-410` worktrees (0007); the other
  codex worktrees (`codex/kneg-330` and the speaker-rename `worker-1` at 0006,
  `codex/notes-frontend` at 0004, `codex/frontend` at 0002) and the locked `kneg-141-frozen`
  (0001).

Each ref's newest migration was read on 2026-10-08 with `git ls-tree` over
`crates/storage/migrations/`. The refusal is read from sqlx's migrator and `lib.rs`; it was not
run against a profile here.

- **Before the first run of merged dev,** back up the database: `knegiswhisper.db` and its `-wal`
  and `-shm`, with the app closed. There are no down-migrations, so going back means restoring
  that copy.
- **An older worktree** runs only against a disposable profile (`KW_AUTOMATION_PROFILE`, debug
  builds) or after a rebase onto merged dev.

**Rulings.** The run's ledger is git-ignored, so its rulings are kept here, one line each, with
what each costs if it is wrong.
- KNEG-409 deletes the recording only for a note saved with a whole-file transcript, never typed
  notes alone or the live partials. If wrong: a partials-only meeting keeps a file the owner
  wanted gone (said in the outcome and now the note).
- KNEG-409 counts a successful local-streaming transcript as complete, so its recording is
  deleted: for that route the stream is the final transcript, and only failure partials keep the
  WAV. If wrong: a local-streaming user loses a file they could have re-transcribed (no
  re-transcribe feature exists).
- KNEG-364's microphone check is a 5 s test a button starts, not an always-on preview, which
  would light the OS microphone indicator whenever Meetings is open. If wrong: the owner wanted a
  continuous meter before recording.
- KNEG-371's meters are `aria-hidden` decoration, not `role=meter`: ten updates a second can't be
  announced usefully. If wrong: screen-reader users get no level information.
- KNEG-371's publisher re-sends a steady level every 200 ms (the brief said only on a change of
  0.01), or the page's 400 ms staleness would blank a steady sound. If wrong: about five extra
  events a second per source while steady.
- KNEG-412: Meetings' Start sends `wantSystem && systemAudioAvailable`, as the call card does.
  If wrong: a Start while system audio is unavailable no longer asks Rust to try it (Rust would
  have recorded the microphone only anyway).
- KNEG-370 keeps Corti's "en" default when two languages are chosen (Corti takes one), and lets
  imports share Dictation's language. If wrong: a two-language Corti user, or a cloud import in
  another language, is told the wrong language; the note says what was sent.
- KNEG-330 derives a Whisper model's languages from its id (`kb-whisper-*` Swedish, `-en`/`.en`
  English, else many), pinned by a test against the registry. If wrong: a future model with an
  unusual id is mislabelled until that test catches it.
- KNEG-330's language filter starts at "Any language", with no purpose filter. If wrong: the
  owner wanted a dictation/meetings filter.
- KNEG-368: a whole-file pass on this computer after cloud live captions says "Transcribed on
  this computer · live captions by {provider}", since the bare line could read as a privacy
  claim. If wrong: the owner wanted the shorter line.
- KNEG-368 records the live provider whenever it sends audio off the computer, even when that
  session produced no captions (refused at connect, say). If wrong: a note can say "live captions
  by X" where none arrived.
- KNEG-368: shared-folder packages don't carry `transcribed_by`; the format is unchanged. If wrong:
  shared notes lose their attribution.
- KNEG-365: the three paths that leave a WAV unattached keep its `.meeting.json` and remove only
  the notes sidecar, so a later recovery keeps the name and folder. If wrong: an orphan
  `.meeting.json` lingers beside an orphan WAV until that WAV is recovered or discarded.
- KNEG-362 leaves people without an email out of the People list, since the email is the
  identity. If wrong: imported name-only people can't be filtered by.
- KNEG-362: the summary prompt's participant hint sends display names only, where it sent the
  first 256 characters of the JSON, emails included. If wrong: the model loses spelling hints
  from emails.
- KNEG-362: a summary queued but not started doesn't fail when people change; it starts from the
  note as it is then. A running one may still stop and offer Retry. If wrong: a queued summary
  uses the newer people list, which is what the person just entered.
- KNEG-362: People sits after "Not in a folder", keeping the folders and their unfiled notes
  together. If wrong: the owner wanted it directly under the folder list.
- KNEG-401's column is `trashed_at`, since `deleted_at` is OpenWhispr's sync tombstone and on the
  forbidden-column list. No cost recorded: the alternative was refused by the schema check, not
  weighed.
- KNEG-401: Delete moves to Trash without a dialog, with Undo; Delete forever and Empty trash ask
  first. If wrong: the owner wanted a dialog on every delete.
- KNEG-401: the local API's `DELETE` moves a note to Trash and the API then treats it as gone
  (404), one meaning of delete on every surface. If wrong: the documented "real and immediate" API
  delete changed; reverting is one handler.
- KNEG-401's Delete forever and Empty trash use `delete_attached`'s order (checkpoint, then remove
  the files inside the deleting transaction, then commit), overriding the plan's commit-first
  order, so a recording deleted forever can never come back as an Interrupted meeting. If wrong:
  notes can be left in Trash without their recordings, after a failed removal or commit (an error
  is shown) or an app crash/force-quit between removal and commit, or a power loss before the commit reached the disk (none is), and pressing again
  finishes.
- Process: Task 3's minors 1-6 went to Task 4, and Task 5's minors 1-3 to Task 6, since those
  tasks edited the same paths. If wrong: those diffs were larger than their briefs.
- Process: the final fix wave was Important 1 and 2, Minor 1 and 3, and two cheap deferred minors
  (the memoised transcript check, and Trash's focus). Everything else from the reviews becomes a
  Linear follow-up, and the by-hand checks go on KNEG-378. If wrong: those follow-ups wait for a
  later pass.

---

## 2026-10-07 (latest) — six one-answer issues: KNEG-331, 367, 415, 394, 407, 406

The owner answered six issues on 2026-10-07, each with the recommended option. What the answers
left open was decided here.

- **KNEG-406, a transcript hit opens at its row.** Each transcript segment is now indexed on its
  own (`0008_transcript_rows.sql`), with the rowid packing the note id and the row's position:
  `id * 2^20 + position`.
  - **Judgement call: the packed rowid.** An UNINDEXED `note_id` column would make every note
    delete scan every meeting's rows. External content means twice the objects, and a trigger
    that drifts silently. Re-tokenising in Rust could not match unicode61, so it would guess. A
    rowid range is read as a range by FTS5.
  - **Which row:** the note-level query asked of each row alone, the best bm25 first. If no
    single row holds every word, there is no row and the note opens as before. A hit in the
    notes never gets a row.
  - **The rows and times come from the same parse** (`transcript::parse_stored`, which replaces
    two copies) and the same `rows()` as the Transcript tab, so the two cannot disagree.
  - **Only the transcript's own update re-indexes** (`AFTER UPDATE OF id, transcript`): autosave
    and summary writes update `notes` constantly.
  - **Selecting never plays.** `showSource`, which summary links use, plays the row; the search
    path is split out of it and only selects. The `transcript-search` visual check counts
    `play()` calls from before the page loads.
  - **The cost to old builds.** A build without 0008 refuses to open a profile that has it:
    sqlx raises `VersionMissing(8)`, shown as "could not open the database". Nothing is damaged,
    since the refusal comes before any write. But the kneg-404 and kneg-410 worktrees, built
    before this, can no longer be run against the owner's real profile until they are rebased.
    `set_ignore_missing` was not used: it only helps builds made after it, and it hides real
    downgrades.
- **KNEG-415, your own server's key.** The self-hosted route always read slot `custom`, and
  nothing declared it.
  - **Judgement call:** its `usedFor` comes from one named fact in the generator (the slot the
    self-hosted route reads), not a hand-written list. A reasoning-core test resolves a typed
    URL and requires that slot to be declared and used for reasoning. That keeps the registry's
    rule that `usedFor` is derived rather than restated.
  - Speech-to-text's custom endpoint reads the same slot, but no screen can choose it, so the
    row says "Cleanup and summaries" only.
- **KNEG-407, KB Whisper Small, Medium and Large.** Pinned from downloads at the revisions the
  Hugging Face API gave, each agreeing with the stated LFS digest.
  - **Judgement call:** "slower; best for imports and meetings" goes by size (500 MB or more),
    not by id. The upstream Medium, Large and Turbo are bigger than KB Medium and Large, and a
    list labelling only the KB ones would imply the others are not.
- **KNEG-367:** the summary names its model, by the registry's name when it lists the id. Where
  the transcript went is not shown, as the owner chose: the stored `provider` can't say it,
  because a typed URL wins over it.
- **KNEG-394:** Discard asks first. After a yes it asks Rust whether the meeting is still
  running, because the question holds the page, and a meeting stopped from its own window
  meanwhile would otherwise show "no meeting is being recorded" as a failure.
- **KNEG-331:** Ready's mark is grey. Key caps keep the Kit's outlined key, not the filled one
  the issue proposed. The owner declined switches, keeping the native checkbox for the reasons
  `styles.css` gives.

## 2026-10-07 — KNEG-414: a Whisper model change is refused while the server is in use

KNEG-388 refused a dictation *start* during a model switch. This is the reverse: a switch, an
engine update or a Stop while something is using `whisper-server`. Each of those stops the server,
and nothing checked whether a request was in flight. **Read from code and pinned by tests; not
reproduced in the running app. The wiring into the four users is not under test.**

- **Who uses the server, and for how long.** Mapped before designing, and wider than the issue
  said:
  - a dictation's request, from just before its health check to the answer (the route is resolved
    at Stop, so a recording holds nothing);
  - a meeting on the `local` provider, for as long as its live windows go to the port captured at
    Start;
  - **every** meeting's whole-file pass, whatever the live provider, unless a Parakeet model is
    selected;
  - an import, from reading the port to the end of its transcription, ffmpeg conversion included.

  The issue's claim about the Dictation page was wrong: its chip is held for the whole dictation
  (`routeHeld` is non-null in every state but idle). It isn't held during a meeting or an import,
  and Settings › Transcription holds nothing.
- **Changes refuse; uses wait.** `ServerUsers` is one `tokio::sync::RwLock<()>`.
  - **Uses** take the read side and **wait** while a change holds the write side. A dictation
    stopped mid-switch therefore reads the new model's port. Before, it read the old model's
    healthy port until `stop_inner` cleared it, and was killed mid-request.
  - **Changes** take the write side with `try_write` and are refused while any use holds it.
  - Nothing ever waits for the write side, so a use never queues behind a waiting writer, and a
    use can wait on `operation` in a revive without deadlocking. The type's doc says never to add a
    `write().await`.
  - The precedent is `local_llm`, which refuses start, update and stop while a request runs.
- **The refusals name the use.** "Not now: a dictation is being transcribed. Try again when it's
  done." Then a meeting, an import, "already changing", and a fallback. Per-kind counts choose the
  sentence. When `try_write` fails, a `try_read` probe comes first, so a dictation *waiting* behind
  a running change doesn't turn "already changing" into "a dictation".
- **Starting the model already running is not a change.** It stops nothing while the server
  answers its health check, so it is allowed during a use, but holding a read, with the model
  compared after the read is had. A server that fails the check is restarted, the old risk named
  under "Not changed" below.
  - A stress test of the design found the race this closes. A start of A read "A" as running while
    a switch to B was under way, joined no lock, and then stopped B under the dictation waiting for
    it.
- **Where the meeting's use lives.** It is a field of `ProviderBuild`, moved into the pump's task
  and dropped when the pump returns. In `Live` it would outlive a live transcription that ended on
  its own (stalled, recording without a transcript). It would then refuse "Update the speech
  engine" with a meeting that is no longer being transcribed, just when a dead server needs it.
- **Side fix, same command.** A refresh restarted the server through `start_model_inner`,
  bypassing `start`, so the state stayed at Loading and Settings kept saying so after an engine
  update. Both now go through `record_start`.
- **"Stop and use a provider instead" stops first.** It used to move dictation to a provider and
  then stop the server. Once the stop could be refused, a refusal left the route moved beside a
  "Not now" that said nothing had happened (found by the branch review). With the stop first, a
  refusal changes nothing.

Not changed: a revive inside a use can still restart the server, after a failed two-second health
check. That is an old risk, not a new one.

**Refusals are shown in view.** KNEG-343 put every Settings error under "That didn't work." with
the error's own text under Details. That also buried `local_llm`'s existing "Try again after it
finishes", whose whole content is what to do, and would have buried these.
- Every refusal now starts "Not now: ", and `FailureLine` shows such a sentence as the visible line
  (`src/lib/refusal.ts`). Tests on both sides pin the prefix.
- Checked in headless Edge against dev fixtures, not the Tauri window:
  - "Use for dictation" and "Update the speech engine" on Settings › Transcription show the
    refusal in view;
  - a raw error still reads "That didn't work." with its text under Details;
  - the Dictation chip shows the refusal and isn't left at "Starting…".
- Not exercised: the text-model refusals on Local text models, because the fixtures have no
  installed text model to start.
- Seen, not changed: Settings › Transcription shows every error at the top of the page, so a
  refusal of a button far below it is above the fold.

---

## 2026-10-07 — KNEG-416 and KNEG-417: two leftovers from the KNEG-343 review, each hiding a defect

- **KNEG-416, company accounts.** The leftover was a Rust reason naming "Enterprise connectors",
  a section the page no longer has. Behind it, `dispatch_for` answered `NeedsConfig` for every
  company account without reading the store, so the cleanup menu, which enables only `ready`,
  never let a set-up Bedrock, Azure or Vertex account be chosen.
  - **Judgement call:** a set-up account is now choosable for cleanup although none has made a
    live call (KNEG-54). Summaries already allowed it, and the page says no request has been run
    against a real account.
  - "Set up" means what the account's own form reports: stored, readable and valid. Something in
    the slot that no longer reads stays "isn't set up yet". This was tightened after the branch
    review found "Can be used" beside "The saved settings can't be used".
  - The local route is "This computer" there now, as on the Summaries menu and the "Currently"
    line.
- **KNEG-417, the tools' entry point.** Thirteen scripts compared `resolve(argv[1])` with
  `import.meta.url`, which Node sets to the real path. Through a junction they did nothing and
  exited 0, which a test reproduced on both pin tools.
  - **Judgement call:** all thirteen were fixed rather than the one flagged, since for a CI gate a
    vacuous pass is the same defect. They share `tools/ci/entry.mjs`.

---

## 2026-10-07 — KNEG-388: a model switch interrupted by a dictation undid itself, and push-to-talk's release could start a recording

KNEG-388 was filed as "the hotkey can start a dictation while a route switch is in flight". Reading
the code to fix it found that the damage is on **Stop**, not Start, and reaches further than
dictation. **Read from code and pinned by tests; not reproduced in the running app.**

- **A revive undid the switch.** Switching the local Whisper model from A to B stops A first, so
  the port is empty while B loads. Anything needing the server in that window revives it: a
  dictation stopped then (the route is resolved at Stop), a media import, a local meeting.
  `ReviveRemembered` reads the remembered model, which is still A because `local_server_start`
  stores B only once it is up. It waited on `operation` behind B, ignored B's result (the join
  matched the same model only), then stopped B and started A: A running, B stored, the page saying
  B. A recording started *before* the switch reaches it, so refusing starts alone could not fix it.
- **The fix is a revive-only join** (`LocalTranscription::revive_model`): a revive that waited
  behind a start which succeeded uses that server, whatever its model. `start_model`, the user's own
  choice, is unchanged, so a switch to C queued behind B still starts C.
  `a_revive_that_waited_behind_a_switch_keeps_the_model_switched_to` fails against the old join;
  that was checked by putting the old join back.
- **The refusal the issue asked for.** `RouteSwitch`, a count held for the whole of
  `local_server_start`, which only a person choosing a Whisper model for dictation reaches. A start
  meanwhile is refused with "Dictation didn't start: the transcription model is still changing. Try
  again in a moment." It reaches the floating microphone and the Dictation page through the
  existing failed outcome. Launch-time resume and revives do not hold it: refusing dictation while
  the remembered model loads at startup would have been a regression. `local_server_refresh` held
  it too until the branch review: a refresh brings back the model that was running, so a revive
  behind it starts that same model, and the guard only refused cloud and Parakeet routes for the
  length of a download. Remaining window, accepted:
  the two IPC calls after `local_server_start` returns. The server is up by then, so a dictation
  started there goes to the old route or the new one, and both work.
- **Push-to-talk's release started recordings.** The release called `toggle` whatever its press had
  done. A press that was refused, could not open the microphone, or finished a recording the
  floating microphone had started left the session idle, so the release started one that nothing
  would end. Now `press` says what it did (`Pressed::Started` or `Finished`), and the release
  finishes only a recording its own press started (`release_finishes`). This existed before the
  refusal did. The refusal would only have made it easier to reach.
- **A start no longer reports `Cancelled`.** `toggle` answered a start with `Outcome::Cancelled`
  because a start has no outcome, and the hotkey path emitted it. Settings › Shortcuts showed "Last
  dictation result: Cancelled." for as long as the recording ran. The hotkey path now emits nothing
  for a start; the state event already says it. The `dictation_toggle` command still answers
  `Cancelled`, so its TypeScript type is unchanged.

Not covered here, and filed as KNEG-414: a switch was not refused while a local dictation was being
transcribed or a local meeting was running. Fixed the same day; see the entry above.

---

## 2026-10-07 — KNEG-410: the live `local` meeting view skips windows with no speech, and the invented text it was filed for does not happen

KNEG-404 left the windowed `local` meeting provider sending every five-second window to
`whisper-server`, silence included, on the belief that silent windows would come back as invented
text, as 40 s of noise sent whole had.

- **The belief was measured and is wrong for windows.** On 2026-10-07, with `ggml-base` and the
  application's decoder thresholds, 59 silent five-second windows came back empty: 21 in the new
  harness, 13 each from the pink- and white-noise meetings of KNEG-404, and 12 cut from the very
  40 s of noise that, sent whole twice to the same server, came back as "4.0% de la baihaka." and
  "[Answering]". Not tried: other models, or a real room.
- **What the change buys is time.** Each source is silent for much of a meeting, and every silent
  window cost a whisper request, about 1.3 s of `ggml-base`. On 102 s with 21 silent windows of
  33, the live pass took 17.9 s instead of 44.3 s with the same twelve events. The finder took 51
  ms median, 163 ms at worst, against a three-second hop. A slow model falls behind by the rate,
  not the backlog, so a quiet stretch now pays its deficit down instead of dropping audio.
- **Judgement calls, each with its reason in `crates/meeting-core/src/local.rs`:**
  - The provider holds a `FindSpeech` of its own rather than using `WhisperServer::speech_first`.
    That path detects the language with a request of its own when none is set, which would double
    the requests for every window with speech.
  - A window with speech goes whole, not cut to its speech; the event is placed by the window's
    start either way.
  - The edges: speech at a window's edge was found from 0.25 s of it, and 0.1 s was not. Nothing
    is lost even then: the windows overlap by two seconds, so speech up to two seconds lies whole
    inside some window, and longer speech has at least two seconds inside one.
  - A failed search sends the window, as before, and is logged at warn once per run of failures,
    not every three seconds.
  - The search counts against the hop. A test pins that a finder slower than the meeting drops
    audio and says so, as a slow model does.
- **One claim in KNEG-410 was half true.** It said the saved note does not use the live windows.
  It does when the whole-recording pass fails (`meeting/notes.rs`, `select_transcript`).
- **Measured** with `crates/meeting-core/tests/live_windows.rs` (ignored; downloads about 160 MB),
  and the KNEG-404 recordings through a scratch probe. Not checked: a real meeting in the running
  app.

## 2026-10-06 — KNEG-404: long recordings find their speech first, and the server's own VAD is not what does it

Upstream's Silero rule was ported to `kw_audio_core::vad` and never called, so every import and
every meeting's whole-recording pass went to `whisper-server` whole. Measured on 102 s of ten
sentences under pink noise (`ggml-base`, `b4938`): rows started up to 7.0 s before their speech
and ended up to 16.2 s after it, and 40 s of noise alone came back as invented text.

- **Upstream's route was measured and refused.** Upstream passes the VAD flags to the server.
  Its detector is accurate, but it joins the speech with 0.1 s of inserted silence and maps that
  0.1 s across the whole original gap, so a boundary next to a gap lands anywhere in it: starts
  up to 31 s early, ends up to 26 s late, on `b4938` and `b5130` alike. It also leaves the
  mapping table behind for the next request that does not ask for VAD, and with VAD on, language
  detection returned one language instead of three. An end correction was tried and abandoned:
  when the start was on the wrong side of a gap it produced rows that did not contain their
  speech at all. The numbers are in KNEG-404.
- **What was built instead** is KBLab's easytranscriber and WhisperX design
  (`kw_transcription_core::speech`): `whisper-vad-speech-segments`, which ships in the archive
  the app already installs, lists the speech with the Silero model the app now bundles; the
  speech is chunked; each chunk is its own request; and its rows are moved onto the recording's
  clock by the chunk's start. There is no mapping step to get wrong.
- **Judgement calls, each with its reason in the code:**
  - Chunks split at any pause of 2 s or more, and hold at most 30 s. A prototype that merged
    regardless of pauses let whisper stretch one row over a 12.6 s gap.
  - The language is detected once, on the first 30 s of speech, and every chunk is sent with
    it. Per-chunk detection on short chunks could flip between chunks, and whisper given the
    wrong language translates. Detecting once is also what a whole-file request did.
  - No speech found means no request at all: `Inference::Empty`, so silence can neither invent
    text nor echo the vocabulary prompt.
  - Anything that stops the search (no tool, no model, a WAV that is not 16 kHz mono 16-bit
    PCM, a tool that fails) sends the recording whole, as before, with a warning in the log. A
    worse transcript, never a lost one.
  - The model is bundled (the owner's choice) and checked against its pin once at startup. A
    model on a non-ASCII path is refused: the finder exited 127 with no output under `Åsa ö`.
  - `ServerOptions` lost its `vad` field and `build_args` its VAD flags. A field that must
    never be set is a trap, and `--vad` at start-up would apply to dictation too.
- **Measured** with `crates/transcription-core/tests/speech_first.rs` against the real server,
  tool and model, on 102 s of the fixture repeated under a noise floor: sent whole, 6 rows for 8
  sentences, the first starting 20 s before its speech and one ending 15.5 s after it; speech
  first, 8 rows, one per sentence, starts within 0.28 s and ends within 0.34 s of the speech;
  noise alone `Empty`. Wall time 6.56 s against 4.65 s whole: each chunk is a full 30 s
  decoder window, so the gain is in where rows sit, not in speed.
- **Not done:** the windowed live `local` meeting provider was left sending every
  five-second window, silent or not; it skips silent ones since KNEG-410 (2026-10-07), where the
  invented text this entry expected from them was measured and did not happen. The Linux archive
  was not checked for the finder; without it a recording is sent whole. Neither whisper.cpp bug is reported upstream; that is outward-facing and the owner's
  call. A real meeting recording has not been through it yet.

## 2026-09-26 (second) — KNEG-326: speaker labels never attached on a whisper engine, and the note's own sentence pointed the wrong way

The owner asked why every meeting on the streaming model ended with "Speaker labels were asked
for and not applied: the transcription pass returned no timings". It was not the streaming model.

- **The note is not built from the live provider.** Whatever ran during the meeting, the saved
  transcript is a second pass over the finished WAV through the *dictation* engine, and the live
  events are only that pass's fallback. With no sherpa model selected for dictation (cleared on
  2026-09-17 when a whisper model was chosen; one local engine at a time), the pass ran on
  `whisper-server` with `base`.
- **Whisper only sends timings when asked.** `WhisperServer` requests `json` unless built with
  `.timed()`, which switches to `verbose_json`; media import has done that since 2026-08-31.
  `transcribe_whole` built the server bare, so whisper answered one string, `timings` was empty,
  the diarizer ran anyway, and `labelled` had nothing to attach its turns to. Every whisper
  meeting with the setting on since 2026-09-01 got the sentence; only a Parakeet engine, whose
  CLI prints onsets unasked, ever produced labels.
- **The explanation in the code was stale.** The match arm's comment and KNEG-124's closing note
  both said `Text` "still arrives from a server started with `--no-timestamps`". That flag had
  gone on 2026-08-31; `Text` arrived because the request asked for it. `timed()`'s own doc said
  "dictation and meetings want one line of text", written the day before speaker labels needed
  timings. All three corrected, KNEG-124 by a comment rather than a rewrite.
- **The fix is one call, put where a test can see it.** `notes::whisper_for_note` builds the
  server `.timed()`, and a unit test pins it through a new read-only `asks_for_timings()` on
  `WhisperServer`. Nothing in a running application can be asked what it sent, which is how a
  bare constructor went 25 days unnoticed. The pass costs about 45% more wall clock on whisper
  (measured 2026-08-31), which media import already pays, and a whisper meeting note now gets
  timed rows as well as labels.
- **What the correlation was.** The streaming model was chosen on 2026-09-25 and the three
  meetings of 2026-09-26 all ran on it. The same sentence would have appeared that day on the
  `local` whisper provider or on a cloud provider.

Not measured: whether `base`'s `verbose_json` segments are fine-grained enough for `assign` to
attribute usefully (KNEG-124 left that open; it still is). Not run: a meeting on the fixed build.
See the bench check.

---

## 2026-09-26 (first) — KNEG-322 to KNEG-325: a day of sidebar and editor asks, and two things the worktree found

A sequence of small owner requests on the notes view, each shipped as it came, and two defects
that were only visible because the work moved into a git worktree.

- **KNEG-322, a note opened a little way down.** Two mechanisms, both measured in headless Edge
  against the fixtures: the pane outlives the note inside it and clamped the previous note's
  offset against the new note's first layout (122px in a 480px window), and an open request from
  the title bar search scrolled the article into view at "start", which parks it flush with the
  pane's edge past the padding (21px). One layout effect now puts the pane at the top when the
  open note or the request changes; the scroll-into-view effect is gone.
- **KNEG-324, tooltips.** Windows' title bubble replaced by one `Tooltips` component in the main
  window: it lifts the `title` out of the attribute while the pointer is on the element, so the
  browser never draws its own, and puts it back afterwards. The arrow is two clipped triangles,
  not a rotated bordered square: at 150% scaling the square's hairlines anti-aliased and its base
  met the box with notches, seen by the owner and then at 8x over the DevTools port. Positions
  are snapped to device pixels. The meeting panel and the overlay keep native tooltips by design.
- **KNEG-325, the sidebar.** Notes drag into folders (the browser's own drag, a private payload
  type the file-drop guard ignores, a "No folder" strip while a filed note is in the air, the same
  move as the right-click menu). Folders come first; their headings are set like note titles and
  lose the count; entries are one line with the creation time as the tooltip; every gap in the
  list is 0.3rem, after a measurement found the folder-to-first-note gap three times that because
  of a default list margin nobody had reset.
- **Marked text in the editor** is Milkdown's control grey (`--crepe-color-hover`), the same for
  `::selection`, a block-selected paragraph and a pressed list row, after two rounds with the
  owner over which of Crepe's colours they meant (the band at 40%, then the grey).
- **KNEG-323, found by the worktree.** The dev app would not start from a fresh worktree: sqlx
  refused the database because migration 6 was recorded with a CRLF checksum. The main checkout's
  working copy of `0006_note_workspace.sql` carries CRLF despite `.gitattributes`, git normalises
  on compare so it reads as clean, and the running app had applied those bytes. Repaired on the
  owner's machine (row updated to the LF checksum, file rewritten); the guard test is still to do.
- **Running the dev app from a worktree** also hit cmd.exe's PATH limit: this machine's PATH is
  6.5k characters of repeated blocks, npm adds a `.bin` entry per ancestor at every layer, and
  `tauri dev` spawns a second npm layer; from four directories deeper that crossed 8191 and the
  nested npm could not find `vite`. Deduplicating PATH for the launch fixed it; the build shares
  the main checkout's target directory.

Nothing above has been dragged with a real pointer; see the bench check.

---

## 2026-09-25 (sixth) — KNEG-321: the notes sidebar groups by folder, and one call had to be added to make folders usable

The owner asked for two icon swaps (new note, new folder), for the folder button to go, and for
expand and collapse buttons beside new folder. The list was flat, so there was nothing for those
two buttons to act on: the folder button had opened a filter (pick one folder, delete it), and
that was the whole of what folders did. Agreed with the owner: the list groups notes under
collapsible folder headings, unfiled notes first, the two buttons open or close every folder, and
the filter goes.

Two things fell out of reading the code:

- **No screen could put a note into a folder.** `folderId` was used by the list filter and
  nowhere else, so every folder was empty by construction. The note's right-click menu now has
  *Move to folder*.
- **No call could take a note out of one.** `notes_update` (and the notes core's `update`) reads
  `folder_id: None` as "leave it alone", which is right for a partial update and leaves "no folder"
  unsayable. `notes::set_folder` and `notes_set_folder` are the one place that can unfile, and
  they leave `updated_at` alone because filing a note is not working on it.

Collapsed state is session state, not a setting: a setting needs a key and a screen under the
settings audit, and which folders were closed an hour ago is not worth that. Selecting a note by
search, by a link from elsewhere, or by moving it opens its folder so the selection is never
hidden. *Delete folder* lives on the heading's right-click menu and says that the notes are kept.
The grouping is a pure function with four `node --test` cases. Not clicked by anyone yet.

---

## 2026-09-25 (fifth) — KNEG-320: `cargo test` killed the running application's Whisper server, twice

The owner saw *Local model server exited … exited with exit code 1 after 90 seconds* on the
Dictation page after the KNEG-318 run. The dev log had two of them, at 20:31:35Z and 21:11:11Z
(the watcher polls every five seconds), each while `cargo test` ran on the main checkout and each
about a minute after `tauri dev` had relaunched the application and it had pre-warmed its server.
Exit code 1 is what `TerminateProcess` leaves. The application's own line — *the sidecar exited on
its own; nothing asked it to stop* — was accurate: the application had not asked.

The test `reaping_with_no_record_does_nothing_and_does_not_fail` in `local_model.rs` called
`reap_stale` on a runtime built by the tests' `local()` helper, and that helper used
`LocalTranscription::new`, whose PID store is the application's own `sidecar-pids` directory. On
a machine where the application is running, that directory names the live server. The reaper
read the record, confirmed the command line through `sysinfo`, and did what it is for. The test's
comment said "the first launch on a new machine", which is the one condition a developer's
machine never satisfies. The sibling native test had already solved this for itself with a
`tempdir` store; the fix moves that into `local()` (one directory per test process, held in a
`OnceLock`) so no test in the module can reach the application's records, and a test pins the
property by comparing the two directories.

Two things worth keeping: **the reaper cannot tell a live server from a stale one, by design**, so
anything that runs it against the production directory from outside the application will kill
the application's server — a second instance, a test, a tool; and a side effect that only shows
on a developer's machine with the application open is invisible to CI by construction, which is
why it survived every green run since the reaper landed.

---

## 2026-09-25 (fourth) — KNEG-318 and KNEG-319: a speaker gets a name, and the voice-recognition spike says "not yet, and not that way"

The owner asked to say who "Speaker 1" is, and then whether the application could recognise the
same voice in later meetings from a setting. The first is built (`19e97f3` Rust, merge
`90a682d`; `bf1566c` frontend, merge `2e6946d`; two Codex workstreams, one
repair round). The second was measured rather than built, and the numbers are in
`SPEAKER_RECOGNITION_SPIKE.md`.

### The rename: the table was waiting, and four readers had an empty map

`speaker_mappings` had sat in the schema since the first migration with a documented
"candidate owner" and no writer. `transcript::speaker_name` already preferred a mapping over the
placeholder. So the work was a `speakers` module with three functions, a raw `speakerId` on every
transcript row so a screen can address the rename, and the same map threaded through the four
places that had been passing an empty one: playback rows, the five export formats in the desktop
app *and* in the local API, and the summary prompt with its source-linked rows. Decided on the
way:

- **A rename is a note edit and lives beside the note**, one row per raw label, never a rewrite
  of the segment JSON. An empty name deletes the row, so "Remove name" and "back to Speaker 1"
  are the same operation.
- **Suggestions are the note's calendar participants first, then names used on other notes**,
  and never a name already on this note. No voice matching sits behind them; a suggestion is a
  spelling, not an identity.
- **`speakerId` is absent when a typed name already wins.** Found in review: round one set it for
  every labelled segment, and an imported segment with a typed name would have offered a rename
  that changed nothing. The doc comment was right and the code was made to match it.
- **The summary prompt now reads `Speaker 1` for an unnamed diarised speaker** where it used to
  read `speaker_0`, because it resolves through the same function the screen uses. A summary
  that already exists is not regenerated by a rename; the next Generate uses the names.
- **The label is the control.** In the Transcript tab the speaker label of a diarised row is a
  button that opens one form above the list; capture-source rows ("You", "Others") keep a plain
  span because they are not people.

### The spike: route 2 is out on one fact, route 1 needs labelled voices

Prepending a reference clip to a recording changed that recording's own cluster count in ten of
twelve runs, so the "let the diarisation CLI do the matching" route would make every meeting's
speaker turns depend on which voices are enrolled. Out. Embeddings from the CAM++ model the
application already ships separate voices cleanly on diarisation turns (not on transcription
segments, which was the first pass's own confound) and carry a voice across recordings made the
same evening at 0.89–0.93 against unrelated voices at 0.81 or below — but the five single-voice
recordings score like strangers against each other, and nobody has labelled who speaks in any of
them. The threshold and the accuracy claim need a labelled set before a settings surface is
built on them; that is the next step on KNEG-319 and it belongs to a person. The in-process route
needs no new download: the archive already pinned for the `sherpa` sidecar carries
`lib/sherpa-onnx-c-api.dll` with the speaker-embedding functions, and the installer only extracts
`bin/` today.

---

## 2026-09-25 (third) — KNEG-317: the provider select remembered nothing, and the offer recorded with something else

The owner reported that Settings > Meetings shows OpenAI Realtime selected on every start, whatever
was picked before. The cause was one line: the select's value was `chosen ?? usable[0]?.id`, React
state seeded from nothing, so the screen "set the meeting provider" (as `ui-surfaces.json` says) for
exactly as long as the component lived. The same reading found the other half: the notification
window's Record button started every offered meeting with a hard-coded `"local"`, so a person who
had picked a cloud provider on the screen and pressed Record got a different one, and nothing on
either surface said so.

### What was decided

- **One key, `meetings.provider`, written on change.** Saved when the select changes rather than at
  Start, because the report is about a choice made and then not used — a person can pick the local
  provider, start no meeting that day, and still expect it there tomorrow. The setter refuses an id
  this build has no client for (`config::resolve_client`, the same sentence `start` gives), so the
  key can never hold a provider that cannot be started.
- **The fallback never writes.** A saved provider that cannot be used right now — the local one with
  no model server running is the everyday case — is named on screen with its availability reason,
  and the first usable provider is selected in its place without touching the setting. The
  alternative, saving whatever the select ends up showing, would forget the choice on the first
  start without the model server, which is the report again one day later. The rule is a pure
  function in `lib/meetingProvider.ts` with six `node --test` cases, because the three inputs
  (chosen now, saved earlier, usable at the moment) have an order of authority that a `??` chain in
  a component would not state.
- **The offer uses the saved provider too**, falling back to `local` only before anybody has chosen.
  Not moved into Rust: `meeting_start` keeps its explicit `provider` argument, and the two callers
  ask the same command for the same value.

### Verified, and not

The commands round-trip over mock IPC (`tauri-test`: absent reads as `null`, an unknown id is
refused and leaves the key untouched, `local` reads back), the selection rule is tested, and every
gate passes. Not measured: the select showing the saved provider after a restart of the built
application, and `MeetingStatus.provider` naming the saved one after Record on an offer. Both are in
`BENCH_CHECK.md` § 2026-09-25 (third).

---

## 2026-09-25 (later) — KNEG-298: the meeting box becomes a notes panel, and the focus rule turned out to be tao's, not ours

The owner asked, with a Granola screenshot, for the meeting window to be a note surface during a
meeting: the Notes section's Milkdown editor, and a toggle between *My notes* and the live
*Transcript*. Four decisions were taken with the owner before any code: notes go into the meeting's
own note; the box opens as the panel when recording starts; two views only; the window may take
focus like a normal window while recording. Built as two sequential Codex workstreams — Rust
foundation `3a0d0c4` (merge `9e5bd07`), frontend `81d7164` (merge `23fac71`).

### Three facts that decided the design

- **No note exists while a meeting records.** `keep` creates it after the whole-file pass with an
  always-empty body, and nothing is persisted live. So typed notes are held by a `NotesDraft`
  managed state, mirrored to `<recording>.notes.md` beside the WAV after every autosave, written
  only by a command the meeting window may call, and consumed by `keep` as `NewNote.content`. A
  note is now created when there are segments *or* notes; cancel keeps non-empty notes as a
  notes-only note and `MeetingOutcome::Cancelled` carries the id. Nothing recovers an orphaned WAV
  or sidecar after a crash — that predates this work for the WAV and is filed as KNEG-316.
- **The raw non-activation treatment never survived a show on its own.** Read in tao 0.35.3
  (`platform_impl/windows/window_state.rs`): `apply_diff` regenerates `GWL_STYLE`/`GWL_EXSTYLE`
  from tao's own flags on every flag change, show and hide included, with `WS_EX_NOACTIVATE`
  present iff `FOCUSABLE` is clear. The `WS_EX_NOACTIVATE` that `set_non_activating` wrote was
  dropped by the next show and came back only because `status()` re-applied the full treatments on
  every call. And the builder's `focused(false)` sets `MARKER_DONT_FOCUS`, which the stored flags
  keep forever (the clear happens on a by-value copy), so every show of this window is
  `SW_SHOWNOACTIVATE` — including the show `set_focusable(true)` triggers on a visible window. So
  the durable form of non-activation is the builder's `focusable(false)`, activation is one
  `set_focusable(true)` granted in `start` after the show, and it is revoked in `stop`/`cancel`
  after the hide, never on a visible window. Finishing stays activatable for that reason. The
  overlay already used `.focusable(false)` with a comment that named the symptom without the
  mechanism; the mechanism is now written down.
- **Milkdown's block handle needs the hosting window's Tauri drag-and-drop handler off** — the
  KNEG-258 lesson again, this time for a Rust-built window (`.disable_drag_drop_handler()`), which
  the capability audit's rule G could not see. Rule G now reads Rust builder chains and a declared
  list of editor-hosting labels; rule H keeps that list attached to reality. The panel root stays
  the drag region and the editor, transcript and tab bar opt out with `data-tauri-drag-region="false"`.

### Found in review

- The activation-mismatch warning treated the `Starting` phase as running, so every meeting start
  would have logged a spurious warning while the Meetings screen polled status. One-line repair.
- The frontend worker stopped with `wrong_premise` because one sentence of the brief's docs
  section said "non-activating outside recording" while the Rust keeps the window activatable
  through the transcribing strip. The worker was right and the wording was the orchestrator's.
- Accepted with a note: `MeetingPanel.tsx` imports `clock` from `MeetingNotification.tsx`, which
  imports the panel — a module cycle that works because the function is only called at render
  time. `clock` belongs in `lib/`; a nit for the next pass.

### Measured, and not

From the owner's running dev instance after the Rust merge (`EnumWindows` by pid,
`GetWindowLongW`, `GetWindowDisplayAffinity`): the idle meeting window reads `WS_THICKFRAME` set,
`WS_MAXIMIZEBOX` clear, `WS_EX_NOACTIVATE` set, affinity `0x11`. That is the builder half of the
rule. **Not measured:** the recording half — `set_focusable(true)` clearing the style after the show
without activating, the panel opening at 440×560, typing, the transcript tab, block-handle drag —
all of which need a meeting to be started and a person at the keyboard. The by-hand list is in
`BENCH_CHECK.md` § 2026-09-25 (later). The `cargo build --workspace` gate reads exit 101 while the
owner's instance runs because cargo cannot replace `knegiswhisper-desktop.exe`; the workspace built
with the binary excluded and the desktop crate built as a library, and the running instance is
itself the post-merge build.

---

## 2026-09-25 — KNEG-315: the meeting box becomes movable, resizable and themed, and two of the five findings were the orchestrator's own

The owner asked for the meeting notification to be movable and resizable, to stay out of screen
shares, and — mid-run — to match the application's colours and look. The first two were built by
one Codex worker in two rounds (`2805b17`), the fourth by a second sequential worker (`2948902`),
both merged `--no-ff` (`1946e4a`, `c90c953`). The third needed nothing: `apply_treatments` already
sets `WDA_EXCLUDEFROMCAPTURE` and KNEG-60 measured it effective on 2026-09-07.

### Choices, and the alternatives they beat

- **Resize is the OS's, not ours.** tao 0.35's `WM_NCHITTEST` handler hit-tests the edges of any
  undecorated window that is `resizable` and not maximized (`event_loop.rs:2178`), so the whole
  feature on the Rust side is `.resizable(true)`, `.min_inner_size(392, 92)` and
  `.maximizable(false)`. The alternative — a pointer-driven resize through a command, in the shape
  of `persistent_overlay::overlay_drag` — would have needed a grip and could only grow the window
  right and down, which for a bottom-right window is the wrong two directions.
- **Move is Tauri's drag region, not the microphone button's hand-rolled drag.** `overlay_drag`
  exists for docking, orientation and an input region the notification does not have. Tauri 2.11's
  `drag.js` accepts `data-tauri-drag-region="deep"` and refuses to start a drag from a `BUTTON`, so
  one attribute on the panel root covers every state without touching the buttons. **Believed,
  not measured:** that the OS move loop works under `WS_EX_NOACTIVATE`. Nothing in the tree had
  tried `start_dragging` on a non-activating window; the by-hand check is in `BENCH_CHECK.md`.
- **A capability of its own, not a wider `notifications.json`.** `core:window:allow-start-dragging`
  is granted by `capabilities/meeting-window.json` to the `meeting` window alone; the update
  notification stays on `core:event:default`. `maximizable(false)` is why `internal_toggle_maximize`
  is deliberately not granted: `drag.js` sends it on a double-click.
- **The backend measures the window; the renderer sends nothing.** `meeting.notificationPlacement`
  is written by two window-gated commands that read `outer_position`/`inner_size` themselves. The
  panel only says *something moved*, 250 ms after the last `tauri://move` or `tauri://resize`.

### Found in review, not by a test

1. **Every programmatic placement re-saved itself.** `restore` runs on every show and `reset`
   repositions a visible window; both fire move/resize events, and 250 ms later the panel asked the
   backend to save the rectangle it had just been given. A first-run window therefore acquired a
   saved placement after one show and stopped following the work area; a reset re-saved the default
   it had just cleared. Fixed by recording the physical rectangle after each programmatic placement
   and skipping a save whose rectangle equals it — exact, where a timer would have raced a user who
   drags within the window. Round-two brief; the round-one brief had said such saves were
   acceptable, so the finding was the orchestrator's as much as the worker's.
2. **A cascade defect that no gate can see.** `.notify-live-expanded { display: none }` was declared
   before `.notify-live { display: flex }` at equal specificity, so at 392×92 the expanded caption
   rendered as a second flex item after the Stop button. CSS has no gate in this repository; reading
   the file top to bottom is the evidence, and the repair brief asked the worker to write down which
   rule wins in each case.
3. **The theme worker reversed a documented decision because the brief told it to.** The brief asked
   for a `--warn` token; the `:root` block carries a comment explaining why `--warn` was removed
   from the theme. The worker replaced the comment rather than flagging the premise. The review
   caught it because the diff deleted a comment; the fix keeps the amber as a panel-local light/dark
   pair with a comment reconciling it, and restores the original comment verbatim. The same round
   also deleted `.notify-empty { background: transparent }`, the rule that keeps a stranded render
   invisible (KNEG-167). Lesson for briefs: a mapping that tells a worker what colour to add is not
   licence to overwrite the comment explaining why it was taken away.

### A Contracts gate that was already red on `dev`

`tools/capability-audit/scan.test.mjs` asserted six window builders in the real tree; the tree had
eight since KNEG-257's vocabulary IPC tests added two mock windows, and the KNEG-258 line-number
assertion had drifted too. It failed at `c17cbec` before this work touched anything. Nobody saw it
because the full CI cannot be dispatched (KNEG-276). The inventory refresh in `2805b17` fixes it.

### Measured, from the built application

`target/debug/knegiswhisper-desktop.exe` at `1946e4a` (Rust identical to `c90c953`), started with
`KW_AUTOMATION_PROFILE` on a disposable profile, windows enumerated by process id and read with
`GetWindowLongW` and `GetWindowDisplayAffinity` thirty seconds after launch:

| window | `WS_THICKFRAME` | `WS_MAXIMIZEBOX` | `WS_EX_NOACTIVATE` | topmost | affinity |
| --- | --- | --- | --- | --- | --- |
| `KnegisWhisper meeting` | **yes** | **no** | yes | yes | `0x11` |
| `KnegisWhisper update` | no | yes | yes | yes | `0x11` |
| `KnegisWhisper overlay` | no | yes | yes | yes | `0x11` |
| `Dictation languages` | no | yes | yes | yes | `0x11` |
| `KnegisWhisper` (main) | yes | yes | no | no | `0x0` |

So the builder flags took, the treatments still apply, and the other three panels are unchanged.
Not measured: any of it under a real mouse — see `BENCH_CHECK.md` § 2026-09-25.

---

## 2026-09-15 — KNEG-258: the block handle could not drag, and the cause was a default nobody wrote

Dragging a paragraph by its handle in the note editor did nothing. It had never worked: `NoteEditor.tsx`
has exactly one commit and `tauri.conf.json` has never carried a drag-and-drop setting, so this was not
a regression, it was the feature arriving broken and nobody trying it until now.

### The chain, read from source rather than guessed

Milkdown's block handle moves a block by HTML5 drag and drop. `@milkdown/plugin-block` sets
`draggable = true` on the handle, and on `dragstart` fills `dataTransfer` and sets `view.dragging`; it
does not perform the move itself — every one of its own `dragover`/`drop`/`dragend` callbacks returns
`false` and leaves the transaction to ProseMirror's `drop` handler. So the move needs a drop.

The `main` window did not set `dragDropEnabled`, and `tauri-utils 2.9.3` defaults it to `true`
(`config.rs:1947`). With it on, `wry 0.55.1` calls `SetAllowExternalDrop(false)` on the controller and
then walks the WebView2 child windows calling `RevokeDragDrop` on each and registering its own
`IDropTarget` — one that reads `CF_HDROP` and nothing else (`webview2/drag_drop.rs`). The drop half of
an in-page drag never reaches Chromium. Tauri's own doc comment on the field says it outright:
*"Disabling it is required to use HTML5 drag and drop on the frontend on Windows."*

The `dragstart` still fires, because that half is internal to the renderer. That is why the drag looks
like it begins, and why the defect reads as "dragging is broken" rather than "nothing happens".

### Measured, because a config change that is not observed is a guess

A scratch probe drove real `SendInput` mouse input at the running window — hover the first paragraph,
read the handle's rect through the WebView2 debugger, press on it, move in six-step increments to the
bottom of the third paragraph, release — and recorded every drag event that reached the page. Two runs
of the same probe against the same build, one key apart:

| | drag events reaching the page | paragraph order | saved markdown |
| --- | --- | --- | --- |
| Before | `dragstart`, `dragend` | unchanged | unchanged |
| After | `dragstart`, `dragenter` ×2, `dragover` ×30, `drop`, `dragend` | Alpha moved to last | Alpha moved to last |

**Synthetic events would have proved nothing.** A CDP-dispatched `dragstart` passes in both builds: the
question is whether the *OS* drag loop reaches WebView2, and only real mouse input asks it. The probe
also refuses to report at all when `SetForegroundWindow` fails — one run produced "nothing moved"
purely because the window never took focus, and a false negative that looks exactly like the defect is
worse than no run. It aborts the same way when the press would not have landed on the handle.

### What the fix costs, and the guard that pays it

With no drag-drop handler registered, wry leaves `AllowExternalDrop` at WebView2's default, and a file
dropped on the window navigates the webview to that file — the application replaced by a picture of a
cat until it is restarted. Tauri had been swallowing those by accident. `src/lib/fileDrops.ts` refuses
them on purpose: `dragover` and `drop` on `window`, bubble phase, and only when `dataTransfer.types`
contains `Files`. An in-page drag carries `text/html` and `text/plain`, so the editor is untouched —
checked in a real browser with real `DragEvent`s, not only in the unit tests, because a made-up event
object cannot tell you that `types` is the right property to read.

Nothing is lost by refusing them. Crepe's `imageBlock` has no drop path and no Crepe feature this build
mounts pulls `@milkdown/plugin-upload`, so a dropped file had nowhere to go. Accepting one is a separate
decision and would start in that module.

### The gate

Rule G in `tools/capability-audit/scan.mjs` fails when the frontend mounts the block handle and a window
in `tauri.conf.json` has not given Tauri's drag and drop up. It reads the *default*, not the absence of
the key, which is the whole point: a reader that only reported an explicit `true` would have passed the
tree that shipped this. Run against the unfixed tree it named `NoteEditor.tsx:53`, the window, the key
and the edit.

This is the same shape as rule F and as KNEG-171 before it: a platform default that is invisible in the
tree, that no test on this machine would fail on, and that needs the gate to read the thing that is
*not* written down.

---

## 2026-09-07 — KNEG-171: the fix was one word, the lesson is the gate

`security.capabilities: ["default"]` had sat in `tauri.conf.json` since the shell landed on
2026-08-25 (`7a5a348`), when `default.json` was the only capability file. KNEG-168 added
`notifications.json` on 2026-09-04 and left the list alone. Tauri treats a non-empty list as an
allow-list (`tauri-utils 2.9.3`, `acl/mod.rs`, `get_capabilities`), so the new file was parsed,
written into `gen/schemas/capabilities.json` — which is why that file looked like proof — and never
compiled into the ACL. The fix adds `"notifications"` to the list. Keeping the list rather than
deleting it was a choice: an explicit list is a second place where a reviewer sees which windows may
do what, and with rule E it can no longer drift from the directory.

**Why a gate and not a comment.** Rule E in `tools/capability-audit/scan.mjs` fails when a
capability file is not enabled by the list, and rule A now counts only enabled capabilities. Run
against the unfixed tree it named the defect exactly; the same gate had passed that tree for three
days because it read the files and not the list. The general form is worth stating: a gate that
checks an artifact exists must also check the switch that decides whether the artifact is used.

**What the panel showed once it could hear.** Recording state, clock, Stop and caption all rendered
on the first real recording — KNEG-163's fill fix, KNEG-164's read-back and KNEG-165's caption
running in their own window for the first time. Two things were wrong that nobody could have seen
before: the second line stays `starting…` for the whole recording because `sources` is read once at
mount and never again (KNEG-172), and the caption shows the head of a partial that this provider
grows to 230 characters, so the live edge sits behind an ellipsis (KNEG-173).

**Small measured facts.** `tauri dev` rebuilds and relaunches on a `tauri.conf.json` change in about
50 s, and the WebView2 debugging port survives the relaunch. CDP `Emulation.setEmulatedMedia` does
change `prefers-color-scheme` inside a WebView2 webview. `tauri dev`'s `Running` line carries ANSI
colour codes between the word and the backtick — strip them before grepping for it.

## 2026-09-07 (later) — KNEG-60, KNEG-161, KNEG-166: instruments instead of eyes, and an inert fix

Three "by hand" issues were closed or advanced by building instruments rather than by looking,
through an orchestrated run (two Codex workers, `e75e860` and `19a92a2`, merged `cd17676` and
`d94ac5b`). The judgement calls:

**A probe for capture exclusion, not a screen recorder.** KNEG-60 asked for "a second machine or a
capture tool". A recorder would have answered for one product; `capture_probe` answers for the three
capture APIs recorders are built on (GDI `BitBlt`, Windows.Graphics.Capture, DXGI Desktop
Duplication), with an unexcluded control window beside the excluded one so a capture path that
cannot see its own known-positive pixels scores `NO ANSWER` rather than `EFFECTIVE`. That control
earned its place on the first run: Desktop Duplication's first acquired frame after `DuplicateOutput`
carries no desktop image when nothing has been presented since, and the probe reported a black
control instead of a false pass. The capture-stack `windows` features are dev-dependencies, so the
shipping crate links nothing new; `PrintWindow` is declared by hand because `windows 0.58` files it
under an XPS feature nothing else wants.

**Headless Edge as the shell's first pixel-level measurement.** KNEG-161's eight claims were
believed from CSS. Edge 152 is the engine WebView2 152 runs, so `tools/visual-check/shell-rail.mjs`
measures computed style and geometry there against the dev fixtures — and says so in its report
header, because fixtures and a real window are different evidence. The fixture banner is removed by
default: it pads `body` by 2.6rem while the fixed rail is not shifted, a misalignment that exists
only in the fixture tab. The tool reports pixels beside the live rem basis rather than asserting
KNEG-160's figures, which turned out to assume a 16px rem in a 14px application.

**WebView2 remote debugging as the way to drive the real application.** Setting
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` before `npm run tauri:dev`
exposes every webview as a CDP target, and `window.__TAURI_INTERNALS__.invoke` works from
`Runtime.evaluate`. Believed from documentation when the brief was written, measured the same
evening. `app-windows.mjs` drives the Meetings screen by its visible controls, not by IPC, because
the question was what a person would see.

**What the instrument found, and why two gates missed it.** During a real recording the meeting
notification window was visible and empty for 60 s. The webview cannot `listen`: `tauri.conf.json`
sets `security.capabilities: ["default"]`, and Tauri enables only the listed capabilities when that
entry is set, so KNEG-168's `notifications.json` was never loaded. Nothing failed loudly — the ACL
denial is a rejected promise the panel discards, `tools/capability-audit/scan.mjs` reads the
capability files rather than the allow-list, and the mock-webview IPC test does not exercise
events. KNEG-171 carries the fix and the gate. The lesson is the one this log keeps relearning: a
fix whose only evidence is that its file exists has not been verified, and the check that would have
caught this is the same check that found it — start a meeting and read the panel.

**Two small measured facts worth not rediscovering.** PowerShell binds `$null` to a .NET `string`
parameter as an empty string, so `FindWindowW($null, title)` finds nothing; enumerate windows or
pass `[NullString]::Value`. And a CDP `Page.captureScreenshot` `clip` is in page coordinates, so a
clip of a fixed element taken after a scroll must add `window.scrollY`.

## 2026-09-07 — KNEG-157: disclose meeting recording attachment failures

The saved meeting outcome now carries `recordingAttached`. Attachment failure
keeps the successful note outcome and original WAV, but the meeting result
explains that playback is unavailable and directs the user to the note's
“Attach recording…” action with the existing recording path. Generated IPC types
and frontend fixtures carry the flag. No migration or automatic retry was added.

A temporary-database trigger forces attachment insertion to fail: the regression
check verifies that the note and recording survive, no attachment is committed,
and attachment succeeds after the fault is removed. Invalid storage keys report
failure too. Frontend tests check the failure/recovery message and its absence
on success; the IPC serialization test verifies the false flag reaches JSON.

## 2026-09-07 — delivery review and persistent import progress

Reviewed recording transactions/cleanup, permission verification and token
revocation, keyboard hook replacement, Whisper startup/watchers and renderer
completion. Added Rust-owned single-import snapshots with operation identity,
stages, elapsed time, provider/model and terminal results. Upload restores status
after navigation and links to the saved note; sidecar-install events stay separate.
The route and local engine are captured before conversion. Failed/busy attempts
remain actionable and the slot is released after failure or interruption.

Parakeet benchmarks reproduced exit 0xC0000409 on long repeated-speech input;
see PARAKEET_BENCHMARK.md. Preserved full native exit status/final diagnostics and
added cancellation cleanup for its child and scratch audio. No native crash cause
is claimed. Fixed the settings audit mutation test to support CRLF and verify
that its intended mutation actually happened.

Automated validation includes the repository gates, Windows workspace and IPC
suites, TypeScript behavior tests, production build and native audio/video
pipeline. Final delivery validation is against an isolated committed checkout.
User-observed evidence and remaining external checks are in BENCH_CHECK.md.
Unrelated icon assets and icon rebuild changes are excluded from this batch.
Publishing, hosted CI execution and merging remain separate steps.

The isolated committed checkout passed 1,776 workspace tests (13 ignored),
375 Tauri mock-webview tests (5 ignored), six TypeScript tests, formatting,
workspace/IPC Clippy, the production frontend build, contract/generated checks
and scanner/CI-selection suites. The existing frontend chunk-size warning remains.
Browser fixtures additionally verified completion restored after navigation and
opening the imported note with editor/transcript controls. That check exposed a
missing development-only `convertFileSrc` mock, now fixed; it is not native audio
playback evidence. The temporary browser preview was closed after verification.

KNEG-170's functional recovery/diagnostics scope is now Done, with the unresolved
Whisper exit cause explicitly linked to open KNEG-96. KNEG-111/KNEG-40 still await
hosted Windows success. The local PR text and complete check/commit inventory are
prepared under ignored `target/delivery/`; no publication was performed.


## 2026-09-05 — hotkeys, API permissions, Whisper recovery and retained imports

Implemented KNEG-115, KNEG-169, KNEG-170/KNEG-96 hardening, KNEG-155 and selective KNEG-111/KNEG-40 CI configuration. The owner approved release-qualified modifier toggles, automatic import retention, repair-then-refuse API behavior and selective PR checks. `Control+Super` remains the default.

- **Hotkeys:** raw press/release events remain available for Hold; Toggle uses a separate qualified activation after full release. Any additional key cancels that candidate until the gesture ends. A separately configured longer modifier chord can qualify independently. The Windows hook probe delivered two qualified activations for two injected clean chords.
- **API permissions:** verify directory and empty exclusive temporary before token bytes; publish and verify before serving. Request admission checks run off the executor; a five-second monitor catches idle exposure. Revocation is permanent for that token, repairs once, stops service and requires explicit retry. Settings, CLI and MCP status retain the failed verdict. An isolated explicit Everyone read grant was detected and removed by the existing ACL implementation; the origin of the real-machine trustee remains unknown.
- **Whisper:** bounded byte-oriented stderr collection survives invalid UTF-8 and keeps unterminated final output. Exit reporting drains for at most one second and reports capture completeness, exit, lifetime and process identity. Conditional PID removal protects newer processes. Serialized startup shares an attempt among overlapping callers, including failure; dictation and imports use one pre-submission recovery path. No second background restarter or transcription retry was added. Runtime diagnostics disclose failure and recovery.
- **Imports:** Rust commits the note and recording together, retaining a validated UUID WAV copy and original basename. Failed copies/transactions remove their generated files. The renderer receives the committed note ID and metadata, with retention disclosure and size. Source files and disabled URL-import policy are preserved.
- **CI:** PRs always run Contracts and select relevant frontend/Windows jobs. Manual dispatch retains the three-platform matrix. No automatic push, release or pin workflow was enabled. File selection includes deletions and renames. Hosted execution has not been observed because these changes have not been published.

Validation: 1,771 workspace tests passed (13 ignored); the Tauri feature suite passed 372 tests (5 ignored). Both Clippy configurations, formatting, repository contracts/scanner suites, TypeScript tests and frontend typecheck/build passed. The existing large-bundle warning remains. Additional focused tests cover the final API lifecycle serialization and startup cleanup.

Native fixture checks passed for audio/video conversion, transcription, persisted recording, playback byte ranges and deletion; concurrent recovery replaced an intentionally terminated owned Whisper process and transcribed successfully. Separate ten-minute idle and repeated-transcription probes saw no unexpected exit; the latter completed 85 requests without errors. These observations do not establish the intermittent crash's cause. See BENCH_CHECK for exact limits and remaining user checks.

## 2026-09-05 — KNEG-162 and KNEG-154: repeatable frontend tests and explicit WAV attachment

`npm test` now compiles TypeScript tests into an ignored output directory and
runs Node's test runner. The navigation suite asserts the intended destination
and group mapping. A wrong-group mutation failed an assertion; an injected type
error stopped before test execution and left no stale compiled test. The CI
Frontend job and README call the same command; workflow triggers stay paused.

Older notes can now attach their original WAV through one Rust-owned dialog
command. Paths never cross this IPC boundary. The original is copied to an
exclusive UUID filename, and the copy is checked sample by sample as 16-bit PCM
mono/stereo WAV before its metadata is inserted. No timestamp-based matching,
transcoding, transcription, replacement, or media-import retention is added.
Failure cleans up the generated copy; cancellation creates nothing. The database
constraints resolve races with another attachment or note deletion.

The note workspace updates only its recording metadata: its editor and autosave
remain mounted. A generation check discards late UI responses after navigation.
Backend tests use disposable databases/files and exercise source preservation,
WAV rejection, failed insertion/copy, duplicate attachment, and protocol ranges.
A separately invoked Windows smoke harness registers the real Notes commands and
playback protocol against disposable data; ordinary test runs never open it.

Validation: 1,753 workspace tests passed (12 intentionally ignored); the explicit
Tauri test suite passed 367 tests (3 ignored, including the interactive harness).
All 134 scanner self-tests, the three TypeScript tests, repository contract checks,
frontend typecheck/build, and workspace Clippy passed. The capability scanner's
inventory now explicitly includes the second mock `main` webview used by the
recording-deletion IPC test. Native picker cancellation, attachment, row-playback
progress, reopening, and source/copy equality were observed; see BENCH_CHECK.md
for the exact scope and remaining by-ear/restart/package checks.

---

## 2026-09-05 — KNEG-153: desktop and API delete the same recording

Both note-deletion surfaces now capture the attachment and delete the note in one
SQLite write transaction, then remove the captured file after commit. The local
API (and MCP through it) no longer skips file cleanup. The shared notes-core
resolver rejects traversal and Windows drive/alternate-stream syntax.

The agreed policy remains best effort after commit: absent files are harmless,
other cleanup failures warn, and the note stays deleted. There is no cleanup queue.
Rollback and concurrency tests use disposable databases and recordings; this is
not evidence of a native dialog or playback check.

---

## Carry-forward — what the next session needs to know

> **All 19 tasks in the plan, plus one added mid-run (Task 20, the SSRF boundary fix), are
> complete.** [BUILD_PLAN.md](BUILD_PLAN.md) covers phases 0–9 as chunks A–J and every chunk is now
> either done or explicitly, permanently deferred with a named reason — there is no "not started"
> left in it. [PHASES_0_6_COMPLETION_PLAN.md](PHASES_0_6_COMPLETION_PLAN.md) keeps the phases 0–6
> detail and the by-hand check that found five real defects; [COMPLETION_PLAN.md](COMPLETION_PLAN.md)
> keeps the phase 7–10 definitions.
>
> **Measured, not asserted, as of 2026-09-04 (after KNEG-168):** `cargo test --workspace` —
> **1740 passing, 0 failed, 12 ignored** (941 at the start of the original run, 1296 at its close on
> 2026-08-27, 1704 and then 1734 on 2026-09-02); parity —
> **103 entries, 4 declared unreachable** (17 at the start, 8 on 2026-08-27), and **all 13 UI
> surfaces built**, with no "surface not built" entry remaining anywhere. The four: **no local-ASR
> model any longer** — all four sherpa models are pinned and installable as of 2026-09-01 — two
> Tinfoil entries (batch transcription
> and meeting-stream, both declined on principle, not unfinished), Apple Calendar (EventKit —
> described in `kw_calendar_core::apple`, implemented nowhere, on any platform), and URL import
> (withdrawn as a command — see the 2026-08-27 entry on the merged security fixes).
>
> Eight became six when `121dc4c` gave the two **Parakeet** models the Settings selector their
> measured runtime had been waiting for; six became five on 2026-09-01 when the streaming protocol
> was measured and `nemotron-speech-streaming-en-0.6b` got a client; and five became four hours
> later when the multilingual Nemotron was pinned. Worth spelling out because an earlier version of
> this paragraph named Parakeet as one of the unreachable pair, which is the opposite of what
> happened to it.
>
> Also worth spelling out: the last of those four moved because a **person pressed the button and
> reported what he saw**, three times. Nothing in the repository was going to.
>
> **The reachability rule, settled and applied repeatedly:** `reachable: true` means a user can
> *configure* the integration through a named, **built** surface — not that the backend code works.
> `reachable: false` is the honest answer for a working runtime with no UI selector (the two sherpa
> Parakeet models), for a capability declared and refused on principle (both Tinfoil entries), and
> for a capability described but implemented nowhere (`calendar:apple`). Four separate times this
> run, a controller brief's arithmetic or premise collapsed "the code works" into "a person can
> reach it", and every time an implementer caught it by flagging rather than complying — see the
> dated entry below, "the reachability rule, stated once and applied four times".
>
> **The most significant finding of the whole run was Task 20's, not a planned task:** the network
> boundary's `https` and `wss` arms ran **no host check at all**, so `https://169.254.169.254/` and
> a redirect to it were permitted under every purpose — the classic SSRF target, unblocked, while the
> documentation called the boundary the control. Fixed centrally in `crates/network-policy`, not
> patched locally, because the gap was general and every existing call site had to be re-audited for
> a newly-refused legitimate self-hosted endpoint (none was found). The review of that fix then found
> a Critical of its own — a trailing dot (`localhost.`) defeated the whole predicate — and the
> more important structural fact underneath both: **the same kind of gap that used to fail closed
> now fails open**, because the fix inverted what a miss in `is_private_host` costs. See "Task 20 —
> the network boundary does not stop SSRF over HTTPS" below.
>
> **`Notes > Upload`'s import paths are now a capability, not an assumption (KNEG-80).**
> `pick_import_file` returned the chosen path to the renderer and `media_import_audio`,
> `media_import_video` and `import_openwhispr` read whatever they were handed; the renderer could
> not *obtain* a path (`capabilities/default.json` is `["core:default"]` and nothing else) but
> nothing *checked* that, so a compromised renderer could name any readable file and, with a cloud
> transcription provider configured, watch it leave the machine. `commands::DialogGrants` now
> records the exact string of every dialog-returned path, and holds its file open, for as long as
> the screen can import it. Those three commands — **the only three in the application that accept a
> path**, enumerated rather than assumed — refuse any other string, and any other file. A failed
> import keeps the grant because retry-after-failure exists today, and no time limit ends it for
> `meeting::Watcher::offered`'s reason. A path whose name does not survive `display()` is refused
> outright, because `display()` is lossy. Tests assert the policy, and one of them calls all three
> commands through a mock window (KNEG-108). **The same call in the running application** is still
> open as item 1 under `BENCH_CHECK.md`'s Task 12 heading. See "a path the renderer could invent"
> below.
>
> **Task 19 audited every manifest entry whose `status` asserts a working implementation exists**
> (`verify-parity.mjs`'s `ACTIVE` set) and found three more instances of the same overclaim
> `platform:aec` was already corrected for mid-run: `meeting-stream:tinfoil-realtime` (status
> `"ported"`, no Tinfoil meeting client anywhere), `transcription:tinfoil` (status
> `"rewired-to-direct-byok"`, the client returns `ClientNotImplemented`), and `calendar:apple` (status
> `"platform-specific"`, `AppleCalendarSource` implemented by nothing on any platform). All three now
> carry `temporarily-deferred`, though for the two Tinfoil entries that status is a compromise, not a
> fit — this manifest's vocabulary has no term for "declined on principle", and each entry's
> `deferral.why` says so rather than letting the status imply the refusal is resource-blocked and
> temporary. A fourth, adjacent overclaim was found outside the `ACTIVE` set entirely:
> `developer:agent-skills` (`kind: "documentation"`) claimed `status: "ported"` naming
> `docs/agent-skills/` as where the rewritten docs live, and that directory does not exist — the
> gate's documentation check only requires a target to be *named*, never that it exist. Also
> corrected to `temporarily-deferred`. See "the ACTIVE-status audit" below.
>
> **[BENCH_CHECK.md](BENCH_CHECK.md) remains, in full, the record of what has actually been run on
> hardware, and chunk E is no longer absent from it.** The 2026-08-25/26 runs covered phases 2, 6
> and chunks A–D. Bench runs on **2026-08-27, 2026-08-28, 2026-08-31 and 2026-09-01** then reached
> chunk E: a meeting recorded, transcribed and saved end to end; two real Teams calls; system audio
> resolving a real output device; and the capture-session measurement behind KNEG-94. Calendars,
> media import, the MCP/CLI screens and the updater are **still green tests and code review only**.
> That file's own by-hand lists say which is which item by item, and nothing on them should be read
> as done until someone actually presses the buttons — including the one KNEG-94 left behind, which
> is watching the offer window appear during a call.
>
> **The cross-cutting gap in all four meeting socket clients is closed at the end of the meeting
> and still open during it (KNEG-79, 2026-08-31).** All four (`openai_socket.rs`,
> `assemblyai_socket.rs`, `deepgram_socket.rs`, `corti_socket.rs`) used to log a provider-reported
> error frame with `tracing::warn!` and never turn it into an `Err`, so a server that accepted a
> malformed session-config frame, stayed open and emitted nothing let a meeting "complete
> successfully" holding an empty transcript. They now record into
> `kw_meeting_core::fault::SessionFault` and both `send_audio` and `finish` consult it, so Stop
> reports the provider's own sentence. `stop()` was fixed with it — a pump failure used to return
> early, leaving the runtime idle and the screen stuck on "Recording" with no working button.
> **The mid-meeting half closed the same day (KNEG-95).** A dead provider now changes the
> indicator instead of leaving it saying "Recording" — a fourth `MeetingState`, the recording
> deliberately left running, and the provider's own sentence on `Settings > Meetings`. See the
> 2026-08-31 (KNEG-95) entry.
>
> **What is still true:** three of the four clients have never met a real provider error, because
> no key exists for AssemblyAI, Deepgram or Corti, so the wiring is what the tests check and not
> any provider's behaviour. See the 2026-08-31 (KNEG-79) entry below, and `BENCH_CHECK.md` item 13.
>
> **Eighteen of the thirty-five local text-generation models could not be installed at all**, and
> the reason was arithmetic in a config file rather than anything in the download path: upstream's
> `sizeBytes` was a base-10 "GB" label multiplied by 2^30 instead of 10^9, so eighteen models
> downloaded in full — 101 GB — and were deleted by a 5% size check on arrival. All 39 objects (35
> models, 4 drafters, 202 GB) are now measured from Hugging Face's `x-linked-size` into
> `LOCAL_LLM_PINS` in the registry generator, and a measured size is checked for **exact** equality
> rather than within 5%. Two related facts worth carrying: `qwen3.5-2b-q4_k_m` was passing the old
> check by 0.0042 percentage points, about 5.6 KB, and two Gemma models were already 2 240 bytes
> adrift from their declared size — upstream re-uploads are real, and the `#[ignore]`d
> `the_measured_sizes_still_match_hugging_face` test in `local_llm.rs` is what catches the next one.
> See the 2026-08-31 entry on the local-LLM sizes below.
>
> **All 39 also carry a SHA-256 as of the same day (KNEG-45), and 32 of them are the publisher's
> stated `lfs.oid` rather than bytes hashed here.** That is a weaker standard, deliberately taken,
> and it is carried through the code as a distinct state rather than a footnote:
> `sha256Measured` in the registry, `DigestCheck::Stated` in Rust, `VerifiedBy::StatedDigest` on
> the wire, and a different sentence on screen. Seven objects — one per publishing organisation —
> were downloaded and hashed to test the metadata before any of it was trusted. `node
> tools/model-pin/pin.mjs --verify-stated` re-reads all 39 in 36 requests and runs weekly.
>
> **The Windows DACL gap is closed as of 2026-08-31 (KNEG-34), and the two things it did *not*
> close are worth carrying.** `kw_security::file_acl` applies and reads back an explicit protected
> access list at all four call sites — the discovery file, its directory, and both of
> `kw_sidecar::pid`'s. Measured with `icacls` from outside the process: three trustees (the process's
> token user, `NT AUTHORITY\SYSTEM`, `BUILTIN\Administrators`), no `(I)` on any of them, on both
> paths. **Deliberately not owner-only** — an administrator can take ownership anyway, so what a
> confirmed Windows result claims is that the *unexpected* trustees are gone and inheritance is off,
> which is narrower and true. The snapshot that used to sit behind that verdict is gone — since
> KNEG-110 both screens re-read the access list on every status request. Still open: **CI compiles
> none of the Win32 code**, because the
> `windows-latest` job is off for every trigger but `workflow_dispatch`. The pure classifier is
> covered on Linux by design — `file_acl::classify` takes plain Rust facts and the measured DACL is
> a fixture in its test module. The three Win32 calls are covered by this repository's first two
> `#[cfg(windows)]` tests and by `cargo run -p kw-security --example dacl_probe`, and by nothing
> unattended. KNEG-111 tracks that gap. See the 2026-08-31 KNEG-34 entry below and
> `docs/BENCH_CHECK.md` finding 2.
>
> **The DACL is now measured on the live file**, not only on test directories: after a normal
> application start, `dacl_probe` reports `SE_DACL_PROTECTED` set and exactly three access entries,
> none inherited. `Jobbdator\CodexSandboxUsers` is gone from the real token file.
>
> **Three smaller items recorded rather than chased.** The `kw-storage` test that failed once and
> passed on re-run during Task 8 was **found on 2026-08-31**:
> `import::tests::no_plaintext_token_appears_anywhere_in_the_target_file`, twice in four hundred
> runs and only under eight threads. The assertion that fired was the positive control — meaning
> the two "no plaintext token here" assertions beside it had just passed against a database file
> whose rows were still in the write-ahead log. Fixed by reading every file the database is made
> of, which is also the stronger claim. See the KNEG-88 entry. The remaining two:
> `apps/desktop/src-tauri/src/meeting.rs` at ~1600+ lines, noted repeatedly and deliberately not
> restructured; and `SherpaModel` in the provider registry carrying no SHA-256 for its model
> archives, unlike `WhisperModel` and unlike the sidecar binaries in `config/sidecars.json`.

Maintained in place. If something here becomes false, edit it rather than adding a note.

### Selective CI is configured; hosted execution still needs evidence

`ci.yml` now configures Contracts on every PR, relevant frontend and Windows Rust jobs,
and the full three-platform matrix on manual dispatch. Automatic push runs remain off.
This replaces the all-manual configuration while keeping the budget pause in the historical
entries below. No new hosted run has been observed; do not describe local green checks as
GitHub Actions evidence. Publishing and merging this batch were not authorized.

### Committed but not usable end to end

| Thing | State | What is missing |
| --- | --- | --- |
| Local transcription (Phase 2) | **Driven by hand** | The core leg is closed: 2026-08-28, in the real application window, dictation into Notepad produced correct text repeatedly on both `whisper-tiny` and Parakeet. Four smaller checks remain and are KNEG-47's — the same dictation in VS Code, the caret never leaving the target window, the `KEEP ME` clipboard round trip, and `Control+Super` mid-dictation. |
| Meeting transcription (Phase 4) | Four clients written, one confirmed | OpenAI Realtime has met a live server; AssemblyAI, Deepgram and Corti are *believed* wire shapes with no key on any machine this project has touched (KNEG-53, KNEG-55-57). Tinfoil is declined on principle, not missing. A dead provider is reported at Stop *and* mid-meeting, with the recording deliberately left running (KNEG-79, KNEG-95). |
| Enterprise reasoning (Bedrock, Azure, Vertex) | `ShapeNotImplemented` | The three request shapes. They refuse honestly rather than falling back, and none has made a live call (KNEG-54). |
| `storage::import::from_openwhispr` | Reachable | Nothing. `Notes > Upload` exposes it (KNEG-71), and it now refuses a path no file dialog returned (KNEG-80). Nobody has imported a real OpenWhispr database by hand (KNEG-90). |
| Local API and CLI (Phase 6) | Reachable, exercised by hand | 2026-08-25: the compiled CLI read history out of a running application. The discovery file's permissions are re-read on every status request rather than remembered (KNEG-110), and on Windows carry an explicit protected DACL verified on the live file (KNEG-34). |
| Calendars (Phase 5) | Built, never connected | `calendar-core`, loopback PKCE, `Integrations > Calendar`. No calendar code has answered a real request (KNEG-82); Apple Calendar is described and unimplemented (KNEG-81). |
| MCP and the integration screens (Phase 7) | Built, never connected | Thirteen tools over stdio, plus both screens and the agent skills. No MCP client has ever driven it (KNEG-91). |
| Media import (Phase 8) | Reachable | Subtitle export is verified end to end against the real server. Diarization and semantic search are not started (KNEG-73). Nobody has pressed *Import* on a real file (KNEG-90). |
| Release (Phase 9) | Never run | The workflow exists, has never been dispatched, and no signing keypair exists (KNEG-43). |
| Agent features (Phase 10) | Not started | Chat agent, voice agent, translation (KNEG-74). There is no chat screen; the local LLM's one consumer is dictation cleanup. |

### Claims that are unverified rather than verified

These are the places where CI going green means "it compiles", not "it works". Each is honest in
`docs/PLATFORM_SUPPORT.md`; the risk is a future session reading a passing build as proof.

- **Nothing macOS-native has ever run.** No macOS hardware, no macOS target installed. The
  non-activating panel, EventKit, and CoreAudio process taps are the three hardest native pieces
  and all three are macOS-only.
- **Windows capture exclusion has never been tested against a real screen recorder.** The
  read-back proves the flag is set on the window. It does not prove any given recorder honours
  it, and no in-process API reports that. Confirming it needs a second machine or a capture tool.
- **Linux has never been run at all**, and several capabilities will legitimately report
  `unsupported` there (content protection is a no-op; Wayland restricts global shortcuts and
  synthetic input).
- **macOS and Linux CI ran for the first time on the Phases 1–4 push.** If either is red, it is
  a first-run failure, not a regression.

### The general lessons, stated once

- **A pin is only a pin if it was measured.** Every digest in `config/sidecars.json` came from
  downloading the asset and hashing it, not from a release note. The catalogue is compiled in with
  `include_str!` for the same reason — a digest in a file the user can edit is not a pin.
- **Test the contract against the real thing once, and everything else against fixtures.** The
  ignored tests (`real_install`, `local_dictation`) exist because a fixture cannot tell you whether
  the pinned digest matches what the host serves, whether the redirect chain is followable, or
  whether the arguments are ones this build accepts. Those are exactly what breaks when an upstream
  release is re-tagged.

- **A denylist that matches nothing passes trivially.** "The tree is clean" and "the patterns
  work" are different claims and only the second one matters. This is why
  `tools/domain-scanner/scan.test.mjs` asserts the shipped patterns still catch real vendor
  strings — a scan result alone cannot tell you the scanner is alive.
- **A frontend type that declares a field the backend never sends renders a fiction, not an
  error.** TypeScript reads the missing field as `undefined` and any UI built on it displays
  something confident and false. `apps/desktop/src/lib/ipc.ts` carries a header comment saying
  so, because the compiler will not.
- **A purpose is a property of the destination, not the feature.** Getting that backwards made
  local model servers unreachable and produced an error message that blamed the wrong thing.
- **Prefer deriving an allowlist over writing one.** The registry-derived cloud-provider set and
  the client-derived meeting allowlist each fix a class of bug rather than an instance.
- **A development build is two processes, and instructions that name one are wrong.** `cargo run`
  starts the Rust half; the window then loads from the Vite dev server in `tauri.conf.json` and,
  with nothing serving it, shows the webview's own "can't reach this page" — while the log reports
  a flawless startup. Both halves were honest and the pair was undiagnosable. A debug build now
  probes `devUrl` at startup and names the fix in the log, which is the general shape: when a
  component cannot see the failure it causes, make the component that *can* see it say so.

### Open decisions

Unchanged from the Phases 1–4 entry, restated here so they are not buried:

- ~~**whisper.cpp source**~~ — **settled.** `ggml-org/whisper.cpp` at tag `b4938`, pinned in
  `config/sidecars.json`. The worry that upstream might not publish usable binaries turned out to
  apply only to macOS: the `b*` tags carry `whisper-bin-x64.zip` for Windows and
  `whisper-bin-ubuntu-{x64,arm64}.tar.gz` for Linux, all containing a real `whisper-server`, and
  those three are now installed and verified from upstream with no vendor dependency at all. The
  tagged `v*` releases carry source only, which is what made this look impossible at first.
  macOS gets an xcframework — a library for embedding in an Xcode project, not a server — so it
  is recorded as `NotPublished` with a reason and needs a macOS CI job of our own.
- ~~**ffmpeg and yt-dlp sources**~~ — **settled.** `yt-dlp/yt-dlp` at tag `2026.08.19` (GitHub
  marks the release `immutable` itself) ships a bare executable on Windows, Linux x86_64, Linux
  aarch64 and — one universal2 binary covering both — macOS, so all five targets are pinned with
  `archive: "bare"`. `BtbN/FFmpeg-Builds` at `autobuild-2026-07-31-14-10` covers Windows and Linux
  only; per its own README it never builds macOS at all, under any tag, so that gap is not a
  missing pin to chase but recorded `NotPublished`, the same shape as whisper-server's macOS gap
  above. That release was chosen over a more recent daily autobuild deliberately: BtbN prunes
  daily builds after 14 days and keeps only the last build of each month for two years, so a dated
  tag alone was not enough here — it also had to be one their own retention policy will not delete
  out from under the pin. The `lgpl` (not `gpl`) variant is used because this project stays wary
  of GPL entanglement (see `docs/UPSTREAM_AUDIT.md`'s reasoning about Pluely) and decode-to-WAV
  transcoding never calls the GPL-only encoders (`libx264`, `libx265`) that variant lacks.
- ~~**AEC helper and the five Windows native helpers**~~ — **settled**, see
  [PORTING_MATRIX.md](PORTING_MATRIX.md). Two corrections came out of looking properly. First,
  this tree never fetched any of them; the claim that they "still come from OpenWhispr release
  assets" described *upstream's* arrangement, not ours. Second, they do not block meetings —
  system audio does, and echo cancellation only matters on speakers.

  The five Windows helpers are reimplemented in Rust rather than rebuilt and published. One
  already was: `windows-fast-paste.c` is `platform::window::send_ctrl_v`. Only the AEC helper
  stays a binary we build, because it wraps WebRTC's audio processing module.

  Worth recording for whoever writes that build: **the two third-party inputs cannot be pinned the
  same way.** Abseil's GitHub archive is byte-stable and takes an ordinary sha256. The webrtc-apm
  tarball is generated per request by googlesource — two downloads seconds apart differed in
  length and digest — so it needs a content digest over the extracted tree, which *is* stable
  across downloads. Pinning that URL by archive hash would fail on every build, and a pin that
  always fails gets deleted by the first person it inconveniences. Both measured values are in the
  porting matrix. Upstream pins both by commit and verifies neither.
- ~~**`nircmd`**~~ — **dropped**, as leaned towards: third-tier Windows paste fallback only, and
  `SendInput` works.

---

## 2026-09-04 (KNEG-168) — four issues, one root cause: two windows were in no capability

The corner-window saga ends with the thing none of it was about. `e0c0250` and `74ca215`.

### What it was

`capabilities/default.json` was the only capability file, granting `core:default` to
`["main", "overlay"]`. The application creates four windows: `main` from `tauri.conf.json`, and
`overlay`, `meeting` and `update` from `pub const LABEL` in their own modules. Tauri v2 scopes
capabilities by window label, and **a window matching no capability has an empty permission set.**
`core:default` is what contains `core:event:default`, which is what `listen()` needs.

So the meeting and update notification panels could not subscribe to any event, and never could.
Every `onMeetingState`, `onMeetingOffer`, `onMeetingTranscript`, `onMeetingOutcome` and
`onUpdateCheckResult` in the two windows written to render them was denied.

The capability's own description said how it happened: *"Least-privilege permissions for the
dashboard and overlay windows."* True when written. The notification windows were built later and
nobody added them.

### The measurement, which is the part worth keeping

A meeting was started with `local-streaming`. The log:

```
11:12:24 INFO meeting notification window ready capture_exclusion=Active{...} non_activating=Active{...}
11:14:35 INFO sidecar ready sidecar=sherpa-stream port=8250 pid=18604
11:14:35 INFO starting microphone capture device="Microphone Array (AMD Audio Device)"
11:14:36 INFO starting system audio capture device="Headphones (Bose QC45)"
11:14:36 INFO meeting started provider="local-streaming" system_audio=true
```

Zero `WARN`. Zero `ERROR`. `set_visible(true)` succeeded — it logs at `error` when `show()` fails.
Microphone and system audio both captured for the whole session. **And the window rendered
nothing.**

The panel's only surviving data source was its mount-time `invoke`, which ran at 11:12:24 when the
state genuinely was idle — custom `#[tauri::command]` calls are not ACL-gated, so that one worked.
The state event two minutes later was emitted and dropped. The panel still believed idle.

The overlay was unaffected because it *is* in the capability list. That is why this survived: the
one panel anybody watched was the one that worked.

### Why four issues explained a symptom each

* **KNEG-163** — the empty panel was *white*. Real, and fixed; confirmed by eye when it went
  transparent.
* **KNEG-164** — the offer was unrecoverable after a missed event. Real code, correct, and
  **unreachable**: the offer event never arrives, and the window is only shown at the moment that
  same undelivered event fires.
* **KNEG-165** — the caption. Its design note recorded the assumption that killed the whole
  investigation: *"`AppHandle::emit` is a broadcast, so the notification window is already a
  recipient."* True of the Rust side. False in practice, because the ACL sits between the
  broadcast and the listener. That line is corrected there now.
* **KNEG-167** — the window visible with nothing to render. The reconciliation is right and useful,
  but the panel was empty because its information was two minutes stale, not because a read failed,
  so the `.catch()` half never fired either.

Each of those was diagnosed by reading, each was internally consistent, and each was downstream of
a permission file nobody thought to open. The lesson is not "read the ACL"; it is that four
consecutive explanations that all fit and none of which was verified on screen should itself have
been the signal.

### The fix, and why it is narrow

A second capability, `notifications.json`, granting **only** `core:event:default` to
`["meeting", "update"]`. What the panels use from JavaScript was enumerated rather than assumed:
`invoke` of this application's own commands, which the ACL does not gate, and `listen` plus the
`unlisten` callback it returns. Nothing else is reachable from either panel, including through
`lib/ipc.ts`. `core:default` would additionally grant window, path, webview, menu, tray, image and
resources permissions to windows that call none of them.

Checked against the regenerated ACL rather than believed: `core:event`'s `default_permission` is
`["allow-listen", "allow-unlisten", "allow-emit", "allow-emit-to"]`. So the grant covers both calls
the panels make — and two they do not. Narrowing to the pair was left undone on purpose: `:default`
is the plugin's own unit of grant, and a bespoke pair would break confusingly the first time a
panel legitimately emits.

### The gate, and the rule that keeps it honest

`tools/capability-audit/scan.mjs`, the ninth of its shape here. Rule A is the defect: a label from
`tauri.conf.json` or a Rust `pub const LABEL` that no capability matches. Rule B is its mirror, so
a fix-by-typo fails. Rule C keeps the exemption manifest attached to reality.

**Rule D is the interesting one.** Rule A finds only labels it can *see*, and it sees them by
recognising a convention — so a future window written without a `pub const LABEL` would be
invisible and A would pass while the defect recurred. D therefore requires every
`WebviewWindowBuilder::new(` to resolve to either a same-file `LABEL` const or a string literal
that is already a known label. A literal naming an unknown window still fails. Both shapes present
today are legitimate, including `media.rs`'s mock-webview test passing `"main"`, so no
test-module special case was needed.

It was proved to fire rather than assumed to: its own `violations()` was run over the real parsed
labels and real builder sites with only the capability list swapped for its pre-fix contents, and
produced exactly the two rule A violations the defect had.

What it cannot check is in its module doc — that a window is *covered*, not that the permission set
is *sufficient*. Expanding `core:default` needs `gen/schemas/acl-manifests.json`, which is
git-ignored and built by cargo, while the Contracts job runs on ubuntu-latest with no Rust
toolchain. A capability that covers a window but omits `core:event` would still pass. Only running
the application catches that.

### Still not verified

That an event now arrives. The build proves the capability is well-formed and the permission
exists; `tauri dev` picked the change up and restarted at 11:33. Nobody has yet seen the recording
indicator, the offer panel or the caption. **Every appearance claim in KNEG-163/164/165/167 was made
against a window that could not receive events**, so all of them need re-checking, not just this
one. KNEG-166 carries the list.

---

## 2026-09-04 (KNEG-167) — the box was still there, and the by-hand check earned its keep

The entry below fixed why the corner box was *white*. A person then looked at it — the check
KNEG-166 was filed for — and reported: **transparent with a dark border, and completely empty.**
Two commits followed, `53b19c7` and `84790cf`. This is the entry where the by-hand check paid for
itself twice over, so it is worth being precise about what each observation bought.

### What two sentences from a user settled

*"Transparent with a dark border"* confirmed KNEG-163's background fix, by eye. That was the first
claim in the whole KNEG-163/164/165 set verified by looking rather than by reading, and it needed
no further work.

*"The box is not there directly after launch"*, plus *"only bottom-right"*, killed the leading
hypothesis outright. The suspicion had been that positioning or `always_on_top` was showing a
window built `.visible(false)` — which would have been a much larger defect, affecting all three
panels. Two observations disposed of it: the box is absent at launch, and the dictation overlay at
bottom-centre is never visible, though it is created and positioned identically. Consistent with
the code, checked afterwards: nothing in `crates/platform/src/window.rs` calls `ShowWindow` or
`SetWindowPos`.

`meeting_detect_probe`, run at the same moment, reported Teams **open but not in a call** and
**nothing holding a capture device**. So the window was up while the runtime had nothing to say.

### Every existing pair was already correct, and that was the finding

The instinct is to hunt for a missing `set_visible(false)`. There isn't one. `dismiss` hides;
`recording_started` shows; both `forget` calls follow a hide; both `Idle` emits have a hide on the
next line; `Transition::Withdraw` hides. All checked.

The defect was structural: **visibility was set only by edges, and nothing ever re-checked it.** A
lost, failed or skipped edge was therefore permanent. Three known ways to lose one — `window.hide()`
failing, which is a warning and then forgotten; the hide in `stop` sitting inside
`if ... finished(generation)`, skipped when a stop is superseded; and a detection poll that ended,
after which no `Withdraw` can ever fire again.

That is a class, not an instance, and it is why the fix is a reconciliation rather than a fourth
paired call.

### Why the reconciliation is safe where it sits, and why it only hides

It runs at the end of `poll_for_meetings`, and needs no new lock and no new ordering. The reason is
worth recording because the whole design rests on it: `may_poll` is `matches!(phase, Idle)` and the
`lifecycle` guard is held for the remainder of the function — its own comment says a start cannot
slip in — so **past the early return the phase is provably `Idle`**. Reading the outstanding offer
under `watch` while holding `lifecycle` matches this file's established `lifecycle` → `live` →
`watch` order, and `live` is never needed.

**It hides only.** The symmetric version was considered and rejected: `set_visible(true)` runs at
the *end* of `start`, so forcing the window up whenever a session was active would flash an empty
panel part-way through `Starting` — the same defect from the other side. It would also fight
`dismiss`, whose entire purpose is a visible offer going away while its suppression stays. So the
show path stays edge-triggered, and the brief said so three times because a worker improving it
into symmetry was the obvious failure mode.

One benign interleaving was found and deliberately left: `stop` releases the lifecycle lock when
`finished()` returns and only then hides, so a poll landing in that gap may hide the window a moment
before `stop` would have. The outcome is identical; the cost is a `warn` line that reads as a defect
when it was a race. Guarding it would mean holding the lock across a window operation, which is how
deadlocks get written.

### The frontend half was a defect nobody had asked about

Found while chasing the first one: **none of the three panel windows handled its mount read
failing.** `void getMeetingStatus().then(...)` with no `.catch()` — and the `void` that tells a
linter the promise is deliberately unawaited also discards the rejection. A failed read set no
state, left the component at `null`, and every one of them renders `null` as "nothing to say".
Permanently, silently.

`Overlay.tsx` was the worst case, and the argument is its own module doc: *"the local user is never
in doubt about whether they are being recorded."* A failed read left it rendering as though the
answer were no, on a window Rust only shows *because* a recording is running. It says
`State unknown` now, with the indicator in its non-recording form — asserting a recording it could
not read would be the opposite overclaim, and both are worse than admitting ignorance.

The fallback is gated on having nothing from *either* source, not merely on the read failing: the
subscription is the other half, and state arriving by event afterwards must render normally. In the
meeting window that falls out of the existing branch order for free.

### Process notes

Both slices were independent — no shared type, disjoint files — so no foundation round was needed;
the sequencing was purely a memory ceiling, and the second worker was launched the moment the first
finished rather than after its merge, so its run overlapped the first one's review.

One change in `84790cf` is the orchestrator's, disclosed in that commit: inserting the new branch
into `UpdateNotification.tsx` left a pre-existing comment describing an `if` two blocks below it.
The comment was moved back onto the branch it explains. A comment-truth defect, not a logic one,
and too small to spend the available repair round on — but not the kind of thing this repository
leaves sitting either.

### What is still not verified

Everything about how any of it looks. The gates prove compilation, bundling, audit parity, 1740
passing tests and a clean `clippy -D warnings`. Nobody has made a panel fail its read, nobody has
seen the caption from KNEG-165, and `cargo build --workspace` has now twice been unable to relink
the desktop binary because a running instance holds it — so the final link step is unverified on
this tree. KNEG-166 remains open with the list.

---

## 2026-09-03 (KNEG-163/164/165) — the white box in the corner, and what one sentence was worth

Started from a user sentence — *"what is the white box that shows up in the bottom right corner
that is immovable"* — and ended as four Linear issues and two commits, `b20acaf` and `2f143b57`.
Worth recording because **nothing in it was found by looking at the window**, the fix was designed
and landed the same way, and KNEG-166 is the by-hand check that still has not happened.

### Immovable needed no investigation

`decorations(false)`, `always_on_top(true)`, `skip_taskbar(true)`, `focused(false)`, plus the
imperative non-activating treatment from `overlay::apply_treatments`, and no
`data-tauri-drag-region` anywhere in `apps/desktop/src`. No frame and no drag surface means
nothing to grab. That half was answerable by reading and stayed answered.

### White was three causes, and separating them was most of the work

1. **`body { background: var(--bg) }` painted inside a `transparent(true)` window.** One bundle
   serves four surfaces, so a rule written for the shell lands in the panels. `--bg` is `#fdfdfd`
   in light mode. Unconditional. In dark mode it paints `#181818`, which reads as deliberate —
   which is the likeliest reason it survived this long unremarked.
2. **`.overlay` and `.notify` asked for `height: 100%` with no chain to resolve against.** No
   `html`, `body` or `#root` rule set a height anywhere in `styles.css`, so it computed to `auto`.
   A 92px window held a ~35px panel with background below it, and `.notify-recording`'s inset red
   edge — the thing that makes "recording" read at a glance — was drawn around the content box.
   Its own comment, "the panel is 92px of fixed height", was describing a panel that did not fill
   them. Also unconditional.
3. **The empty state is then entirely background.** `.notify-empty` is transparent with no
   children, so zero height, and its comment already said it only shows "through a stray render".
   With 1 and 2 present, a stray render is a 392×92 rectangle of `#fdfdfd`.

### A correction worth keeping

The first answer given to the user leaned on cause 3, driven by a missed `meeting-offer` event.
That was overweighted, and KNEG-134 is why: it records the offer window appearing on a real Teams
call on 2026-09-01 "with the right words", so delivery demonstrably works at least sometimes and
the race is intermittent at most. Causes 1 and 2 are the load-bearing ones. KNEG-164 was rewritten
to say so rather than leaving the stronger claim standing.

### The race is real anyway, and is now recoverable

`poll` broadcasts `meeting-offer` and *then* shows the window; the read-once on mount recovered
nothing, because `MeetingStatus` carried no offer and `Watcher::outstanding` held only a provider
id; and `consider` returns `Transition::None` while an offer is outstanding, which is correct for
"one offer per meeting, not one per poll" and is exactly what makes one lost delivery permanent for
the length of the call. `UpdateNotification` never had the defect — `get_last_update_check` exists.
That asymmetry between two sibling windows was the argument for the fix rather than any new
mechanism.

Consuming it has a trap worth naming because a later simplification will want to reintroduce it:
`getMeetingStatus()` is awaited and a withdrawal arrives as `null`, so `prev ?? fromStatus` would
resurrect an offer the user had just dismissed. The event has to win outright, via a ref set in the
listener.

### The caption needed no Rust at all

`meeting-transcript` was already broadcast to every window by `app.emit` — a broadcast to all
webviews, not a targeted send — so the window simply had no listener. The round-2 brief said so and
told the worker to report `wrong_premise` rather than invent an event if it disagreed; it did not.

Decisions, with what they were chosen over. **A third line inside the existing panel**, window
unchanged at 392×92 — three 16px lines plus two 0.15rem gaps is ~53px inside a 92px panel that
centres its content. The alternative was the porting matrix's own unbuilt 460×132 "transcription
preview" role, rejected as a larger claim than the request and recorded in KNEG-166 as the fallback
if ~39 characters proves too few. **Newest event wins regardless of source, with no prefix** —
one line at 392px is about 39 monospace characters and a prefix would spend an eighth of it on
attribution `Settings > Meetings` already shows with room. **Replace, never append** — partials
overlap by two seconds. **`text-transform: none`** — the stylesheet's own rule keeps uppercase off
anything the user authored, and this is speech. **Cleared on `recording-without-transcript` and
`stalled`**, not only on outcome: a caption frozen under "live transcript stopped" would claim words
were still arriving.

One edge was considered and left alone: a transcript event arriving *after* the failure state would
put the caption back under the amber line. It is not reachable — `pump` drains its remaining events
before returning, and the failure state is emitted after `pump` finishes — so guarding it would be
code for a case the ordering already prevents.

### `data-window`, not `data-surface`

CSS cannot ask which window it is, and `:has()` on rendered content would flash the wrong background
before React mounts, so the surface is stamped on the root element from `main.tsx` before
`createRoot`. The attribute name is deliberate: `data-surface` is load-bearing for
`verify-parity.mjs` rule 7, which greps component sources for `data-surface="<surfaceId>"` to prove
a declared UI surface exists. The hash mapping now lives once in `lib/surface.ts`, read by both the
stamp and the router, and `App.tsx`'s switch lost its `default` arm — which is what finally delivers
what its comment had claimed since it was written, that a fifth window is a compile-visible
addition.

### Process: `dev` moved under the run, and a lapsed entitlement stopped it dead

Two things worth carrying forward.

`dev` gained three commits (KNEG-160) between preflight and the first merge, and KNEG-160's scope —
`App.tsx`, `styles.css` — overlapped the frontend half's. The merge was clean because the file sets
were disjoint, but the *plan* was stale, so the diagnosis was re-checked against the merged tree
before the second worker launched rather than after. It held: the rail was pinned with
`position: fixed`, which needs no height chain, which is how it added 251 lines of `styles.css`
without touching either defect. The same run also reset the `worker-1` slot out from under KNEG-160's
own in-flight worker; its branch ref survived, but a shared pool wants a liveness check before
allocation.

And both workers first exited 20 with zero-byte patches: `codex exec` returned 404 from
`chatgpt.com/backend-api/codex/responses` on both transports. The identity token refreshes
independently of the entitlement and the model-list route stays open, so it reads exactly like CLI
version skew. It was not — the `id_token` claims gave
`chatgpt_subscription_active_until: 2026-07-11`. After `codex login` the same claim read
`2026-09-11` and both rounds ran normally.

### What this does not establish

Every appearance claim. The gates prove compilation, bundling, audit parity, 1739 passing tests and
a clean `clippy -D warnings`; they prove nothing about how the panel looks. Light mode is the case
that matters, because in dark mode the defect painted `#181818` and would hide its own fix.
KNEG-166 is open for it.

---

## 2026-09-03 (KNEG-160) — a cap that made the window irrelevant, and a class that styled nothing

Two requests arrived together: pin the list of screens to the left edge so the content can be
wider, and stop thirteen screens sitting in one flat list.

### The cap, not the window, was the width

`.shell` was `grid-template-columns: 12rem minmax(0, 1fr)` inside `max-width: 60rem; margin: 0
auto`. Measured: the content pane was **736px in the default 1000×720 window and 736px on a
maximised 4K display**. Every pixel of a larger monitor went into the two margins. That is the
whole defect, and it means "make the content wider" is one deletion — the cap — plus somewhere for
the freed width to stop.

The rail is `position: fixed` now, `.shell` reserves its width with `padding-left: var(--nav-col)`,
and `.content` is what is capped: `--content-max`, 68rem, centred in what is left.

**68rem is derived rather than picked.** The widest layout in the application is `.note-workspace`,
`minmax(0, 1fr) 22rem` — an editor beside a transcript. 44.5rem of editor, `--row-gap`, 22rem of
transcript is 68rem. And the honest accounting, which is in the token's comment: in the default
window the pane goes 736px → ~728px, a wash, because the 60rem cap was already nearly the whole
window. The gain is that it now *grows* — to 1088px, about +48% maximised on 1920px — where before
it was frozen.

Two dead measurements came out with it. `.note-workspace`'s collapse rule was `@media (max-width:
64rem)`, testing the **viewport** while its container was 46rem — so at the 62.5rem default window
it fired every time and **that layout has never shown two columns in the shipped application**.
Re-derived against the real container width to 80rem. And `.shell`'s comment claimed the sidebar
"scrolls with the page rather than being sticky" while the rule twelve lines below it was
`position: sticky`; it was false when it was written.

### Thirteen peers is a list with no shape

Four top-level destinations — Dictation, Meetings, Notes, Upload — plus **Settings** (Providers,
Transcription, Intelligence, Local models, Calendar) and **Developer** (Local API, CLI, MCP,
Diagnostics). All thirteen destinations survive with the label they already shipped; the two group
names are the only new user-visible strings in the change.

The one filing decision worth recording is **Local models**, which was requested beside CLI and
MCP and is in Settings instead. `config/ui-surfaces.json` calls its surface
`settings.intelligence.local` and files it under `Settings > Intelligence`. A rail that disagreed
with the config describing the same screen would be a second, quieter answer to where that screen
lives, and the config is the one a gate reads. Calendar is in Settings for a plainer reason: it is
an OAuth client-ID paste and a sync. Developer is the four surfaces whose audience is another
program.

The old flat list carried an ordering argument — "a key is useless without a shortcut to dictate
with, and both are useless without knowing where the audio goes". That ordered the *setup* path,
and the setup path is now the Settings group in the same relative order. The argument was moved,
not overturned.

`ViewId` is **derived from the tree** by a conditional type, and the view switch took the `never`
guard from `labels.ts:952`. The chain of `{view === "x" ? <X /> : null}` ternaries it replaced was
exhaustive over nothing: an entry with no matching line rendered an empty pane and no error.

### The reversal, and what caused it

A mechanical check — every class the TSX emits has a rule in `styles.css` — found that
**`nav-group` was on every group header and had no rule at all.** A collapsed `Settings` was
pixel-identical to `Dictation`: nothing said one opened a list and the other opened a screen. CSS
has no equivalent of an unused-variable error, so nothing had objected.

Fixing it broke the design. Expansion was first **derived** from the current view: no state, and a
header selected its group's first child. Add a `+`/`−` marker to that and it promises a press that
cannot happen — a derived-open group cannot be collapsed. Add `aria-expanded` and it says the same
thing to a screen reader. And a header that navigates means looking inside `Developer` from
Dictation lands you on Local API, which is the opposite of putting the options where they can be
seen.

So expansion is explicit state in `App.tsx`, a header discloses only, and `groupOf(view)` opens the
group holding a screen however you arrived. That last part is load-bearing rather than tidy:
Transcription and Intelligence both navigate sideways to Providers, and the error boundary resets
to Diagnostics under `Developer` — without it, all three would leave a collapsed rail with nothing
marked. Collapsing the group you are standing in is allowed, which is what a sidebar with sections
does.

**The smaller design was wrong in a way only visible once drawn**, and the check that exposed it
was looking for a dangling class, not for a design error. Worth remembering which one found it.

### What was verified, and by what

`tsc --noEmit` and `vite build` clean; all 14 node gates green with 118 self-test assertions; both
`--check` generators clean. No `config/` file and no screen component was touched — the parity and
settings gates resolve a surface to its *component* and its `data-surface` marker, so a nav
restructure is invisible to them by construction, which was checked by reading them rather than
assumed.

Three mutations, each red on both checks, each restored byte-identically by SHA-256: dropping the
`mcp` case from the switch, adding a fourteenth nav leaf with no branch, and making `groupOf`
always return `null`. The third is the instructive one — `tsc` caught it only incidentally, as an
unused parameter, so the behavioural assertions are what actually prove that function.

No Rust source changed, and the merged tree is byte-identical to the branch tip, so the Rust suite
is unchanged from `d71fcc9` and was not re-measured. Saying so rather than quoting a number nobody
ran this session.

### What did not close with this

- **Nothing here has been looked at.** `tsc` and `vite build` are the entire frontend gate and
  neither renders a pixel, so every claim about appearance — the fixed rail, the `+`/`−` markers,
  the indent, two columns above 80rem, the narrow fallback below 44rem — is believed from reading
  the CSS. KNEG-161 is the by-hand list.
- **`navigation.ts`'s invariants are gated nowhere.** They were asserted by compiling the module to
  a scratch directory and running `node:assert` over it, which proves it today and catches nothing
  tomorrow. That is the KNEG-147 shape one language over: a check that lives somewhere nothing runs
  it. KNEG-162 records the runner decision it needs.

### Codex was unreachable, and the commit gate is what saved the work

This was invoked as a Codex orchestration and no Codex worker ran. `codex exec` returned **HTTP 404
from `chatgpt.com/backend-api/codex/responses`** on both the WebSocket and HTTPS transports, five
retries each — reproduced on a bare probe in an empty directory outside this repository, on the
cheapest model, and on CLI 0.148.0 and 0.153.0 alike. The upgrade to 0.153.0 was tried on a
diagnosis that turned out wrong: the model cache had been refreshed that afternoon stamped
`client_version: 0.153.0` against an installed 0.148.0, which looked exactly like version skew and
was not. The token's own claims give the real cause — `chatgpt_plan_type:
self_serve_business_prolite`, `chatgpt_subscription_active_until: 2026-07-11` — which is
account-side and not fixable from here.

Claude wrote the patch instead, which is a deviation from that skill's division of labour and is
recorded as one. Everything else about the run was unchanged: worktree, base, ownership, gates, and
the commit as the approval gate.

**And the gate earned itself.** Minutes after `fd22135` was committed, another run allocated the
same `worker-1` slot, reset it to base, and wiped the working tree — the slot's HEAD now reads
`codex/20260903-170718/worker-1-offer-status`. Had the work still been uncommitted in that tree it
would be gone. "Claude owns the commit" reads like ceremony until a concurrent run resets the
directory underneath you.

---

## 2026-09-03 (KNEG-159) — every gate green, and the window was blank

The first time anyone opened the merged KNEG-152 tree, `npm run tauri:dev` showed a white window
with nothing in it. Fourteen node gates, `tsc`, `vite build`, the domain scan of the built
assets, clippy, 1734 tests and the mock-webview IPC suite had all passed the same tree an hour
earlier. This entry is about the gap between those two facts, because the gap is structural and
will be there for the next dependency too.

### The cause, measured before anything was changed

The webview and a browser differ in one thing that matters here: Tauri runs every script after
`Object.freeze(Object.prototype)` (`tauri.conf.json` > `app.security.freezePrototype`). Once
frozen, every property a plain object inherits — `toString`, `constructor`, `valueOf` — is
non-writable, and a strict-mode assignment to one of them on an object that has no own property of
that name is a `TypeError`. That was reproduced without the webview: a throwaway page served by the
running Vite dev server with the freeze inline, loaded in headless Edge 152 with console logging,
died at module load with *Cannot assign to read only property 'toString' of object '#<Object>'*.
The same page with the dev CSP applied and no freeze rendered the whole shell, so the CSP — the
thing the whole KNEG-152 design had been careful about — was not the cause. WebView2 and Edge were
the same build, so neither was engine version.

Two modules do the assignment, and they fail differently:

- **`lodash-es/lodash.default.js`** builds the `_` wrapper at load by copying every method onto a
  plain `{}`, `toString` included. Milkdown imports three lodash functions by name; Rollup drops the
  module from the production bundle, but Vite's esbuild pre-bundle for the dev server kept it
  beside `debounce` and `throttle`. It throws before React mounts. **This is the blank window**, and
  it is a dev-only artifact: the packaged application never had it.
- **`@milkdown/transformer`**'s serializer sets `this.toString = …` in its constructor, one line.
  This one is in production too. It does not blank the application — the shell renders — but
  Crepe's `create()` rejects and the editor never mounts. Found by a second probe that mounted
  `NoteEditor` directly under the freeze, which is the check the first probe did not make.

Every pre-bundled chunk was then read for assignments to inherited `Object.prototype` names. Those
two are the whole list. `rope-sequence` and `prosemirror-transform` write `__proto__`, which is an
accessor and still works when frozen; React's dev build writes `constructor` on an object that
inherits a writable one from `Component.prototype`. Nothing else.

### What landed, and why each piece

- **`src/shims/lodash-es.ts`, aliased from the bare specifier in `vite.config.ts`**: the three
  functions from their per-method modules, so the package index — and with it `lodash.default.js`
  — is never evaluated. Applied in build too, so dev and production load the same modules. Narrow
  on purpose: a fourth import fails loudly rather than reopening the package index.
- **A one-line patch to `@milkdown/transformer` 7.22.1**, carried by `patch-package` on
  `postinstall` (`apps/desktop/patches/`). `Object.defineProperty(this, "toString", …)` defines an
  own property, which a frozen prototype permits; the assignment did not. Chosen over turning
  `freezePrototype` off: that is a hardening this project switched on deliberately, Tauri's default
  is off, and giving it up for one upstream line is the wrong trade. `npm ci` fails loudly when a
  future Milkdown no longer matches the patch.
- **`src/lib/devPrototypeFreeze.ts`, imported first in `main.tsx`**: in a plain-browser dev session
  with no Tauri host, freeze `Object.prototype` before the rest of the graph evaluates. This is the
  structural fix. The frontend worker ran the fixtures in a browser and saw a working editor; the
  browser was lying by omission. Now `npm run dev` fails the way the webview fails.
- **`tools/dev-bundle-audit/scan.mjs`**: runs Vite's own optimizer into a scratch cache — the dev
  pre-bundle is a different artifact from the production bundle and nothing gated it — and fails
  on the lodash module's banner or the transformer's unpatched line. Its first draft matched the
  banner's `// node_modules/` prefix and **passed against a pre-bundle that contained the
  offender**: esbuild writes the path relative to the output directory. That is the gate failure
  mode this repository keeps finding — green because it measured nothing — caught here only
  because the rule was run against the known-bad tree before being trusted, and now pinned by
  self-tests over every path shape seen.
- Vue's esm-bundler feature flags are defined in `vite.config.ts`, which silences a dev warning and
  is what Vue asks of bundlers.

### Verified, and the shape of the evidence

Against an isolated Vite instance on the patched `node_modules`, headless Edge with the prototype
frozen rendered the shell, and mounted `NoteEditor` with a heading, a table and list items and
fired `markdownUpdated` — 45 `.milkdown` elements, zero console errors. `tsc`, `vite build`
(the patched line present in the bundle, the unpatched one absent, lodash's full build absent),
the domain scan and the new gate are green. **Not verified:** the Tauri window itself with these
changes, because the running `tauri:dev` session predates them and must be restarted; the by-hand
script is KNEG-158.

---

## 2026-09-02 (KNEG-152) — a Markdown editor on the note, and the transcript kept out of it

The Notes screen rendered a note's body as read-only text. KNEG-152 replaces that with the
Milkdown Crepe editor, autosaving, and — for a note recorded from a meeting — a transcript panel
whose rows play the matching stretch of the WAV. Six decisions are worth the record, three of them
measured rather than argued.

### The transcript is not in the Markdown

The obvious design embeds timestamps in the note text. It was rejected before a line was written:
editing splits, merges and deletes paragraphs, and every one of those operations silently breaks a
link carried inside the text. The stored segments (`notes.transcript`, a `Vec<transcript::Segment>`
with `timestamp`/`end_timestamp`) already carry the timing; what was missing was a durable
statement of *which file* that timing refers to. That is the whole of the new table:
`note_recordings` (migration `0002`), one row per note, holding a bare file name inside
`data_dir()/meetings`, the duration, an original filename where one exists, and nothing else.
Rows, not phrases: word-level timing is not retained consistently across providers, and estimating
a phrase's interval from character positions would feel precise and often be wrong.

### The renderer names a note id, never a path

The brief suggested Tauri's asset protocol behind a narrow filesystem scope. That would have worked
and was still the worse shape: the renderer supplies a path, a Cargo feature has to be enabled, and
a scope glob has to describe the data directory. What landed is a custom `recording` URI scheme
(`apps/desktop/src-tauri/src/recordings.rs`): the `<audio>` element asks for `/<note_id>`, Rust
looks the row up, `resolve` accepts only a plain file name — no separators, no `.`/`..`, no
surrounding whitespace, `file_name() == key` — and joins it onto the recordings directory. Nothing
crosses the IPC boundary in either direction, `capabilities/default.json` stays at `core:default`,
and the CSP gains one directive, `media-src 'self' recording: http://recording.localhost`, spelled
the way `img-src` already spells the asset scheme.

Range requests are not optional: Chromium's media loader seeks by issuing them, and without `206`
a whole recording is read into memory per request and the scrub bar does nothing. `response_for`
mirrors Tauri's own `protocol/asset.rs` — single range, 1 MiB cap per chunk, `416` with
`bytes */len` for anything unsatisfiable, `HEAD` answered with the `GET` headers — and is pure apart
from the file read, so its fourteen tests need no Tauri runtime. Multi-range headers are ignored
and answered with the whole file, which HTTP permits and nothing here needs.

### Rust computes the rows, so the screen and the exports cannot disagree

`transcript::rows` normalises epoch-millisecond timestamps the way export does, resolves speakers
through the same `identified_speaker` export uses, and emits one row per stored segment without
`merge` — a merged paragraph would play the wrong stretch. A live-partials transcript has no
`end_timestamp` on any segment, so a missing end falls to the next row's start and the last one is
`None`, meaning "to the end". A second copy of that arithmetic in TypeScript is exactly the drift
the generated IPC types exist to prevent, so there is none.

### Two Crepe features are out, and the reason was measured before the dependency was added

A probe bundle of the full `Crepe` class was built and read before `@milkdown/crepe` went into
`package.json`: 1.49 MB of JavaScript plus ~1.5 MB of KaTeX fonts, none of
`config/forbidden-domains.json`'s patterns, and exactly one runtime `<style>` injection — CodeMirror's
`style-mod`, which the production CSP's `style-src 'self'` blocks. The editor is therefore
assembled from `@milkdown/crepe/builder` with eight explicit features and per-feature CSS imports;
CodeMirror and LaTeX are left out (KNEG-156 records that as a decision), and code blocks render as
plain `<pre>`. The check is repeated on the built bundle: the only `createElement("style")` in
`dist/assets/*.js` is react-dom's hoistable-style path, present in the base bundle with the same
single occurrence. The JS bundle grows from 296 KB to about 1 MB minified. Vue, which Crepe's
components run on, injects nothing.

### Autosave is serialised, and the editor is uncontrolled

`lib/useAutosave.ts` debounces at 800 ms and allows one save in flight: a newer edit waits and then
runs with the latest patch, so a slow older response can never overwrite newer typing; a failure
keeps the unsent patch behind a Retry button and never retries on its own. The editor reads its
initial Markdown once and the view re-reads the list from Rust after every save, which is the
pattern every other screen already follows (`useRefresh`'s header says why). Deleting a note now
asks first, and the question names the recording that goes with it.

### How it was built, and what that proved

This was the first real run of the `/codex-orchestrator` skill: two Codex workers in the warm
worktree pool, one on the Rust slice (`gpt-5.6-sol`), one on the frontend (`gpt-5.6-terra`), each
against a base commit (`3110b12`) that pre-wired the shared surface — the migration, the two
`TS`-derived boundary types, the regenerated `ipc-types.ts`, the `ipc.ts` wrappers and the npm
dependencies. Disjoint write surfaces meant both merges were conflict-free. The frontend needed one
repair round for eight mechanical findings; the Rust slice needed none. Two things the run
measured about the harness itself: a worker cannot compile `knegiswhisper` until its slot has a
frontend build, and the harness's quota detection fired on a docs line the model had read — fixed
to require an actual codex failure.

### Not verified, and said so

Nobody had opened the application with this change when this was written. It was opened the next
morning and the window was blank — see the 2026-09-03 (KNEG-159) entry above for why every gate
here was green anyway. The CSP claim rests on the bundle checks above and was **not** the cause;
the seek behaviour rests on Tauri's asset protocol doing the same thing for years. Both remain
believed, not observed, and the by-hand check is a sub-issue of KNEG-152. Known gaps filed under
it: the local API's `DELETE /notes/{id}` orphaned the WAV (KNEG-153; fixed 2026-09-05), notes saved
before today have a WAV and no way to attach it (KNEG-154), imports are transcribed and discarded
(KNEG-155), and an attach that fails after the note is saved is only a log line (KNEG-157).

Measured on the merged tree (`111f1e0`), not on the slices:

    14 node gates                                                  all green
    npx tsc --noEmit / npx vite build / domain scan of dist         clean
    cargo fmt --all --check                                        clean
    cargo clippy --workspace --all-targets -- -D warnings          exit 0
    cargo test --workspace                     1734 passed, 0 failed, 12 ignored (1704 before)
    cargo test -p knegiswhisper --lib --features tauri-test        355 passed
    cargo build --workspace --exclude knegiswhisper                exit 0
    cargo build -p knegiswhisper --lib                             exit 0
    cargo build --workspace (desktop binary relink)                blocked: knegiswhisper-desktop.exe
                                                                   was running from a `cargo run` started
                                                                   17:44, before the merge; everything it
                                                                   links was compiled by the two lines above

---

## 2026-09-02 (KNEG-151) — a doc comment asserted the surface was closed, and now something checks

`DialogGrants`'s doc says of the import commands: *"the only three commands that take a path, so the
surface is closed."* That sentence closed KNEG-80 and two things downstream leaned on it. Nothing
checked it.

KNEG-151 is what happened when it started to drift. `media.rs`'s IPC boundary test named the three
commands in a `generate_handler!` it built itself, and named them **again** in its own assertion
loop. So it proved those three functions refuse an ungranted path, and nothing whatever about the
application's import surface: a fourth path-taking command was in neither list, and dropping one
from `lib.rs:388` left every assertion about it green.

### The audit came first, because it decided the design

Before changing anything, every registered command was read for a renderer-supplied path.
**Exactly three, all three already authorising.** `note_export_to_file` looked like a fourth and is
not — it takes `id` and `format` and opens its own save dialog, so the path never crosses the IPC
boundary; `pick_import_file` is the grant *source*. So the list was not wrong. What was wrong is
that nothing kept it right, which is a different defect and wants a different fix.

### One list, and why not the macro the issue asked for

The issue proposed extracting `lib.rs:388`'s `generate_handler!` so the app and the test share
tokens. That was tried on paper and rejected: `generate_handler!` needs literal paths at expansion
time, so sharing the *import subset* means a callback macro that also has to carry the other 93
commands through it. A ninety-six entry list restructured into macro arguments is a large, risky
diff, and it buys only one of the two directions.

What landed instead is `commands::PATH_TAKING_COMMANDS` — the command's IPC name and the dotted
position of its path argument, once — read by three things:

- **The boundary test drives every entry** over real IPC, building the JSON body from the dotted
  shape. `import_openwhispr` wraps its path in an `ImportRequest` and the other two take the string
  directly; writing those two shapes out by hand is exactly what made the old loop a second copy of
  the list. A fourth entry is asserted by being added.
- **`every_path_taking_command_is_registered`** ties the list to `lib.rs` by reading it with
  `include_str!`. Rust has no reflection over `#[tauri::command]` registration, so text is the only
  way in — the same parse `tools/settings-audit/scan.mjs` already does one language over.
- **`tools/command-audit/scan.mjs`** fails when a registered command takes a renderer path and is
  **not** in the list. That is the direction neither test can see, and the reason a node gate exists
  for it at all.

One consequence of that shape, worth recording because the easy answer was wrong: the list has no
consumer outside tests — the application enforces the grant inside each command, it never
enumerates them — so `-D warnings` called it dead code. `#[cfg(test)]` on the const and
`#[cfg(feature = "tauri-test")]` on the body builder say that plainly, and the node gate is
unaffected because it reads the source as text. An `#[allow(dead_code)]` would have silenced the
lint rather than answered it, which is the same call as the build script in the entry below.

### Three mutations, each confirmed real before being believed

- Delete `media::media_import_video` from `lib.rs`'s `generate_handler!` → `every_path_taking_command_is_registered` fails, naming the command and both remedies. This is the mutation that was invisible before.
- Change `import_openwhispr`'s shape from `request.path` to `path` → the boundary test fails with
  *"missing required key request"*, so the dotted shape is load-bearing rather than decoration.
- Drop `grants.authorise` from `media_import_audio` → the boundary test fails, and instructively:
  the command runs *past* the absent guard and dies at ffmpeg instead. The test is detecting a
  missing check, not a coincidence.

Each mutated file was SHA-256'd before and after restoration. That is not ceremony —
`ENGINEERING_LOG.md` § 2026-09-01 (KNEG-131) records a harness whose `shutil.copy2` preserved mtime
so cargo never rebuilt, and a mutation appeared to survive that had never been compiled.

### The gate's first draft passed, and was wrong

It printed **two** path-taking commands where there are three. `import_openwhispr` was missing —
the one whose path reaches `kw_storage::import::from_openwhispr` and its `exists()` check, which is
to say the one the threat model cares most about.

The cause was a comma. `ImportRequest::path`'s doc comment reads *"the source `transcriptions.db`,
as […] returned it"*, and the field splitter treated that comma as a field boundary. The resulting
"field" ended in `pub path`, so the name test saw a blob instead of a name and the struct-following
case silently did not fire.

**It was caught by comparing the printed count against the hand audit, not by the gate going red.**
It never went red. That is the whole argument for printing the counts that would make a gate
vacuous on every successful run, and for doing the audit by hand first: without a number to compare
against, "OK — 2 take a renderer path" reads exactly like success.
`the_struct_following_case_is_found` is the regression, and it asserts the full set of three rather
than just the one that was missed.

### What did not close with this

- **`authorise` is read for, not placed.** The gate checks the call appears in the body, not that it
  precedes the use of the path. The four pure policy tests and the boundary test cover the
  behaviour; a gate that understood order would need a parser rather than a scanner.
- **A path under a name the scanner does not recognise.** `PATH_NAME` is deliberately generous —
  `path|file|dir|dest|target|location|filename` — because a false positive costs a line of argument
  and a false negative is the defect. A command taking `name: String` and treating it as a filename
  is still missed, and that is the honest limit of reading signatures as text.
- **The test's own `generate_handler!` is still its own.** It has to be, for the expansion-time
  reason above. An entry added to the list and not to that list fails on the assertion, carrying the
  real Tauri error, which is loud enough.

Measured: `cargo test --workspace` — **1705 passing, 0 failed, 12 ignored** across 55 blocks
(1704 + the registration test); the feature-on invocation **341 passing**; `node
tools/command-audit/scan.mjs` — 95 registered, 3 take a renderer path, 3 declared; its self-tests
8 passing; all 14 node gates green.

---

## 2026-09-02 (KNEG-147, KNEG-150) — the better fix was refused by cargo, and running the
gate list found a gate that was already red

`2a5af33` added `every_import_command_enforces_the_dialog_grant_at_the_ipc_boundary`, which drives
real IPC requests through Tauri's mock webview and asserts all three import commands refuse an
ungranted path. It is good coverage of a boundary that had been untestable, and the note closing
the issue it was written for said the gap was now "permanently covered".

**It had never run once.** The body was `#[cfg(feature = "tauri-test")]`, and that feature was
declared in one line of one `Cargo.toml` and named by nothing else in the repository — no workflow,
no script, no document. Measured: with the feature on, the lib block is **340 passing**; with it
off, **339**, and `grep -c every_import_command_enforces` over a whole workspace run returns **0**.

Two consequences, and the second is worse. The assertions did not run. And because the module was
not compiled at all, `cargo clippy --workspace --all-targets` never saw it either, so the test
could have stopped compiling without anything failing. That is how feature-gated coverage usually
dies — not with a red run, but by being dropped from the build graph.

### The fix that should have been right, and the exact reason it is not

The obvious move is to delete the feature and make Tauri's mock runtime a **dev-dependency**:

```toml
[dev-dependencies]
tauri = { workspace = true, features = ["test"] }
```

That looks strictly better on every axis. `cargo test --workspace` and `cargo clippy --all-targets`
both compile and run the test with **no flag to forget**, which closes the worse of the two
consequences by construction rather than by discipline. It needs no CI edit at all. And it makes
the `Cargo.toml` comment's intent — *"Never enabled by the application build"* — a property instead
of a convention, because a dev-dependency cannot be switched on in a release build whereas a
feature can. The workspace is `resolver = "2"`, the version that keeps dev-dependency features out
of non-test builds, so that isolation is real and not hoped for.

It was implemented, and cargo refused it:

```
error: invalid instruction `cargo:rustc-link-arg-tests` from build script of `knegiswhisper`
The package knegiswhisper does not have a test target.
```

The reason the feature exists at all is that `build.rs` must know whether it is building the test
executable. Tauri's mock runtime links dialog support that imports `TaskDialogIndirect`, so the
test binary needs a Common Controls v6 manifest — and that manifest must **not** reach the shipped
application. The un-suffixed `cargo:rustc-link-arg` applies to every target in the package, which
is why the committed version had to strip Tauri's own manifest with `new_without_app_manifest()`;
harmless while the feature was never on for an app build, and unacceptable the moment it is always
on. `cargo:rustc-link-arg-tests` is the only key that expresses the needed scope, and as the error
says, it means a `tests/` target. This is a `--lib` unit test.

**So the remaining route was to move the test to `tests/`, and that is worse than the problem.**
Every one of the 27 modules in `lib.rs` is private — `mod`, not `pub mod`. An integration test
would need `commands`, `state` and `media` made public, plus `MAX_DIALOG_GRANTS` and
`DialogGrants::grant` widened from `pub(crate)`, plus a reconstruction of the `runtime()` helper
that only exists under `cfg(test)`. Opening up a deliberately closed crate to relocate one test
buys nothing the flag does not, and costs the encapsulation permanently.

**Decision: the feature stays, and the reason is now written in `Cargo.toml` beside it** — because
the next person to look at this will try the dev-dependency, and the argument against it is a
cargo error message they will not guess.

### Paying the cost the feature has

A feature's cost is that an invocation can forget it, and for a while every invocation did. So the
flag went into both places that run — `ci.yml`'s rust job and the by-hand list in `README.md` — and
then `tools/feature-audit/scan.mjs` was added so that forgetting fails loudly: every feature
declared in a `[features]` table must be named by some CI invocation, or be exempt in
`config/cargo-features.json` with a reason.

This is `tools/settings-audit/scan.mjs` one layer down, and the parallel is exact. There, a setting
the backend honoured that no shipped screen could change (KNEG-104). Here, a test the repository
declared that no invocation could run. In both cases the artefact existed, had a green suite around
it, and was unreachable — and in both cases the suite was no help, because a suite reports on what
it ran.

**It was checked against the defect it was written for, not only against a clean tree.** With
the `--features tauri-test` dropped from the step but the step left in place — the shape a
careless edit would produce — `node tools/feature-audit/scan.mjs` exits 1 naming
`knegiswhisper/tauri-test` and the remedy. `ci.yml` was restored byte-identically afterwards,
verified by SHA-256, and the gate is green again. So this gate would have caught KNEG-147 on the
day it was introduced, which is a different and stronger claim than "the gate passes".

**The gate's own self-test found a hole in the gate**, which is the reason these self-tests exist.
The first draft dropped a line only when its first non-space character was `#`. The test mutated
the real workflow by commenting out the command — producing `run: # cargo test … --features
tauri-test` — and the gate still counted it, because the line still began with `run:`. A gate
against dead checks that accepts a commented-out check is the same defect one level up. Fixed with
a quote-aware `stripComment`, and the direction of its remaining approximation is deliberate: an
unbalanced quote over-strips and fails rule A loudly, where under-stripping would pass silently.

### Running the gate list found a red gate nobody had run (KNEG-150)

This was not read out of the code; it fell out of running the checks before committing.
`cargo clippy --workspace --all-targets -- -D warnings` **exits 101 on `dev`**:

```
error: used `expect()` on a `Result` value
  --> apps\desktop\src-tauri\build.rs:12:9
   = note: requested on the command line with `-D clippy::expect-used`
```

`Cargo.toml:171-173` denies `unwrap_used`, `expect_used` and `panic` across the workspace, and
says why: this application runs unattended and a panic is a crash the user cannot diagnose. A
build script is inside that policy and nothing exempted it. `git log` on that file has two
entries and the newest is `2a5af33` — **the same commit that introduced KNEG-147.** One commit
added a test that never ran and turned a gate red, and neither was noticed.

It hid because the `.expect` is inside `#[cfg(windows)]`: on macOS and Linux the block is
compiled out and clippy is clean, so only `windows-latest` would have gone red, one job of
three. And CI has not run since well before it.

Fixed by making `main` return `Result<(), Box<dyn std::error::Error>>` and using `?`. **No**
`allow` **was added**, deliberately: a build script does not need an exemption from the panic
policy, because cargo prints an `Err` from `main` and fails the build exactly as it would a
panic. Silencing the lint would have been the easier edit and the wrong one — the policy is
right, and the call really was fallible.

**Worth stating plainly: this pass found the red gate only because it ran the gate.** A green
claim in a document, a closed issue, and a passing local run of a *different* command are three
things that all look like evidence and are not. That is KNEG-147 one level up.

### What did not close with this

- **`cargo clippy --all-targets` still does not lint the boundary test**, since clippy runs without
  the feature. The compile check is now covered by the new test step; the lints are not. Cheap to
  add and it doubles a clippy pass, so it was left. Note that test modules here carry blanket
  `#[allow]`s anyway, which is most of what clippy would have said. Measured while fixing
  KNEG-150: `cargo clippy -p knegiswhisper --lib --features tauri-test -- -D warnings` is
  green at this commit, so the gap is "not enforced", not "unknown".
- **The test builds its own handler list.** `media.rs:1478-1482` calls `generate_handler!` with the
  three import commands rather than sharing `lib.rs:388`'s registration, so it proves *those three
  functions* enforce the grant — not that the application's import surface does. A fourth import
  command added without a grant check would not be noticed, and dropping one of the three from the
  app leaves this test green. Filed as KNEG-151.
- **CI still does not run.** `push` and `pull_request` have been commented out by Actions budget
  since before any of this, so what landed is a correct entry in the declared gate list and a
  correct entry in the by-hand list. Which of those two is doing the work today is the by-hand one.

Measured on the merged tree: `cargo test --workspace` — **1704 passing, 0 failed, 12 ignored**
across 55 blocks, unchanged, plus **340 passing** in the feature-on invocation; `node
tools/feature-audit/scan.mjs` — 1 feature declared, 1 enabling invocation, 0 exempt; its self-tests
13 passing.

---

## 2026-09-02 (KNEG-149) — the decisions that landed in seventeen commits

`e10bc85..2a5af33` is seventeen commits. Two edited a document as part of their product change;
none added the decision record below. This entry is deliberately not reconstructed from diff shape
alone. Each choice and rejected alternative comes from the corresponding Linear issue's problem
statement and implementation note, then is checked against the merged source. Where only the
automatable half landed, that boundary is kept: KNEG-44, KNEG-52 and KNEG-108 are still open.

### A status document describes this build, not a platform's possibilities (KNEG-138, `dac5f22`)

The text-insertion table used to list `CGEvent`, XTEST/`xdotool`, and Wayland portal mechanisms as
though the application implemented them. The backend already answered `unsupported` on every
non-Windows platform. The chosen shape is therefore an implementation-state table: Windows says
what this build does; macOS, X11 and Wayland say plainly that no paste backend is written.

The alternative was not to delete the platform research. It remains in `PORTING_MATRIX.md`, where
candidate mechanisms belong. Keeping it in `PLATFORM_SUPPORT.md` with softer wording was rejected:
a reader cannot reliably distinguish a proposal in a support table from a shipped capability.

### A deferred interface needs evidence the gate can read (KNEG-140, `d2618c5`)

The parity gate used to require a prose `interface` field and never resolve it. That let a deferral
name `notes_core::search::SemanticIndex`, a module that has never existed, for months. Deferred
entries now carry one or more `interfaceEvidence` pairs: a repository-relative file and a non-empty
literal that must still occur in it. The reader fails closed when it is absent, the path escapes the
repository, the file disappears, or the literal moves. All five current `temporarily-deferred`
entries carry evidence; four integrations are unreachable, which is a separate parity count.

A `checkedAt` expiry was considered and not used. A date can be advanced without reading anything,
so it would turn review theatre into a green gate. A naked Rust-looking path was also rejected: the
gate would need to guess how prose maps to modules, traits and deliberate absences. The small
path-plus-literal contract catches the two failures already observed without claiming semantic
proof it cannot provide. It proves that the stated interface evidence remains present, not that the
whole deferral rationale is still correct.

### Product availability cannot be a test precondition (KNEG-137, `7153ee1`)

Three freshness tests used the real sidecar catalogue. Because whisper-server is deliberately not
published for macOS, the two positive controls returned before asserting and the remaining test
reached `NotInstalled` through the wrong branch. The fix uses a synthetic catalogue that publishes
a valid fake asset for all five supported targets and still drives the real wrapper, path lookup,
record I/O and freshness decision. Seven tests now cover `NotInstalled`, `Current`, `Stale`, and all
four `Unrecorded` reasons without depending on a third party's release matrix.

Publishing a fake product asset was rejected: it would make the application claim support that does
not exist. Merely printing "skipped" was also insufficient; that makes vacuity audible but leaves
the decision table uncovered. The fake belongs to the test input, where it can make coverage
portable without changing product availability.

### A union nobody consumes should be removed, not renamed (KNEG-139, `97f166e`)

`unregistrable_or_unhandled` combined two unrelated facts: the cross-platform registrar would not
accept an accelerator, and no implementation handled an action. The shipped dictation shortcut is
in the first set and works through the Windows hook; a chat shortcut could be in the second set and
register successfully. No Rust or TypeScript caller consumed the union.

Another rename was rejected because no truthful single name exists and no caller needs the answer.
The field, computation, fixture value, generated IPC member and assertions were deleted. The useful
signals remain separate: `unhandled` carries why an action is dead, conflicts and cautions describe
configuration, and the registration result says what is live.

### Host-dependent network evidence is an ignored test, not a universal claim (KNEG-92, `c30e1cc`)

The SSRF boundary needed proof at a real socket, including the exemption it intentionally grants to
self-hosted endpoints. The chosen probe discovers this machine's active private IPv4 address,
listens there, drives real HTTP and a TLS ClientHello, and checks that non-self-hosted purposes are
refused before the listener sees a connection. It also checks policy decisions for CGNAT and
`0.0.0.0/8`, and fixed the refusal text so a plaintext-scheme error names its target host.

The probe is `#[ignore]` because opening host listeners is not a hermetic workspace-test property.
Fabricating routes or peers for CGNAT and `0.0.0.0/8` was rejected: that would test Windows routing,
not this policy. The recorded result therefore claims real LAN reachability where a listener existed
and policy admission/refusal for the synthetic ranges, never reachability the host did not possess.

### An offer is a call lifecycle, not a client-process flag (KNEG-134, `0c81f65`)

Teams normally remains open between calls. Keying `offered` to the process both left a stale offer
visible after hang-up and suppressed the next call. `Watcher` now returns an explicit `Offer`,
`Withdraw`, or `None` transition. Same-call suppression and the currently visible provider are
separate state: dismissing clears the window but suppresses only that call; hang-up withdraws and
releases suppression; recording start clears any offer behind the recording indicator. One poll
emits one unambiguous transition, so a second provider cannot silently overwrite the first.

Adding another hide call in the window layer was rejected because it would cure only the visible
symptom and leave re-arming broken. Clearing `offered` on dismissal was also rejected because the
same call would be offered again at the next poll. Both symptoms needed one call-scoped model.

### A warm streaming server is leased and bounded (KNEG-132, `e1041f2`; KNEG-144, `4d0ac15`)

Restarting a 630 MB model between adjacent meetings wastes its load time; keeping it until process
exit wastes memory and leaves a stale process indistinguishable from the live one. The selected
middle ground matches the local-LLM precedent: a meeting acquires an opaque generation-bound
`StreamLease`, release starts a five-minute idle timer, and a later acquisition invalidates that
timer. Lease and process state share one lock so an old timer cannot decide "still idle" and stop a
new meeting's server between the check and the take.

Immediate stop was rejected because the existing same-model warm reuse is deliberate. An unbounded
cache was rejected because it has no owner or release point. A bare delayed task without a
generation was rejected because its stale completion could kill a later session. Every start,
configuration, connection, recorder-start, stop and cancel path either transfers or releases the
lease.

The release point is the end of the live pump, before the independent whole-file transcription
pass. Releasing after offline processing was rejected: that work can take minutes and uses neither
the WebSocket nor the streaming model, so it must not postpone the five-minute clock (KNEG-144).

### `None` in the live slot is not the same thing as idle (KNEG-143, `5848ff6`)

Stopping removes `Live` before the potentially long whole-file pass. Treating that empty slot as
idle let a new meeting start or a new offer appear, after which the old completion could emit Idle
and hide the shared window. The runtime now has an explicit `Idle` / `Starting` / `Recording` /
`Finishing` lifecycle. A start reserves the lifecycle across provider setup; stop moves it to
`Finishing` before taking the resources; both new starts and offer polling are refused until that
session completes.

A generation accompanies the phase. It is deliberately a second defence, not permission for two
meetings: even if a future caller relaxes the no-overlap rule, an older completion cannot publish
Idle, hide a newer window, or clear newer state. Keeping only a `finishing: bool` was rejected
because it cannot identify which asynchronous completion owns the transition. Keeping `Live` in
place until post-processing returned was rejected because those resources have already ended and
the long work needs its own honest state.

### Reconnects and gaps are different evidence (KNEG-52, `9aeb4d5`; KNEG-145, `b5ab930`)

OpenAI Realtime has a hard session limit, so a scheduled reconnect can be successful and expected;
an audio gap is lost work. They remain separate fields and separate sentences. `9aeb4d5` carried
completed reconnects through `MeetingOutcome::Saved`, generated IPC, fixtures and the visible
outcome. That was an observability prerequisite, not completion of KNEG-52: the authorised 62–65
minute live run still has not happened.

The first implementation copied the count only when transcript segments existed. That alternative
lost the very evidence an all-silence meeting could still produce, so `b5ab930` added reconnects to
`NothingTranscribed` as well. An empty transcript means no words were emitted; it does not mean the
provider performed no session work.

### A saved note keeps observations, not diagnoses (KNEG-133, `de009d9`)

The recorder already knew whether each capture source delivered anything but discarded the facts
on the successful-note path. Each source now records one of four observations: not captured, opened
but no blocks delivered, blocks containing only digital silence, or at least one non-zero sample.
Both microphone and system-audio facts are appended to the saved note.

A Boolean was rejected because "nothing" and "digital silence" are operationally different. A
sentence blaming clipping, echo cancellation, a muted device or a failed capture was also rejected:
the run that found the defect could not distinguish those causes. The note says only what the
recorder measured, preserving the evidence without inventing an explanation.

### Note body and transcript preview are two different artefacts (KNEG-136, `8f223e6`)

Meeting provenance was stored in `Note.content` while every Notes surface rendered only an exported
transcript. The Notes screen now has accessible Read note / Close note controls and a semantic,
paragraph-preserving body region for the canonical note content. Empty bodies are stated explicitly.

Folding this text into the transcript export preview was rejected. The body contains provenance and
failure disclosures about how the transcript was produced; the preview is a selectable rendering
of transcript segments in TXT, Markdown, JSON, SRT or VTT. Making one masquerade as the other would
either change exported formats or keep the saved artefact undiscoverable.

### Absence of identity is not a speaker named "Unknown" (KNEG-135, `d5f2667`)

Whole-recording transcription has neither capture-source attribution nor diarisation by default.
Repeating `Unknown speaker` on every cue therefore added no information to the common path. Export
now asks whether the stored fields carry a real identity; anonymous segments omit the label in text,
Markdown, SRT and VTT, and use `null` in JSON. Typed names, diarised identities, microphone and
system identities remain, and anonymous segments remain in segment counts but not speaker counts.

Comparing rendered text with the localised `Unknown speaker` label was rejected. A user may type
those words as a real name, and localisation is not identity metadata. The stored speaker, typed-name
and source fields decide whether an identity exists.

### Shared security evidence gets one renderer and a fresh read (KNEG-146, `d58be7b`)

CLI and MCP consume the same discovery file, but only the CLI screen showed its path, read-back
permissions, evidence and administrator caveat. `McpStatus` now carries the same fresh permission
read, and both screens render one `DiscoveryFileRows` component through the same label helper.

Copying the CLI markup into MCP was rejected because the next wording or caveat change could drift
again while both screens continued to compile. Remembering the startup verdict was also rejected:
the status is evidence about the file now, so each status request reads it now.

### Work-area placement is platform evidence, with an honest fallback (KNEG-44, `c6d7450`)

Windows now reads `MONITORINFO.rcWork`, which excludes taskbars and docked app bars. Meeting and
update notifications use a 24-pixel bottom-right margin; dictation uses deterministic bottom-centre
placement. Arithmetic stays in physical pixels until placement so mixed-DPI coordinates and
negative monitor origins are preserved.

Using full monitor bounds plus a guessed taskbar margin was rejected on Windows because the OS
already exposes the usable rectangle. Pretending the same API exists elsewhere was also rejected:
other platforms retain Tauri's monitor-bounds fallback and log the weaker evidence. KNEG-44 remains
open for the exclusive visual check; unit arithmetic and a real `rcWork` read do not prove where a
person sees all three windows.

### Mock IPC proves the import policy; the OS picker remains by hand (KNEG-108, `2a5af33`)

Pure `DialogGrants` tests proved the policy but not that the exported Tauri commands consulted it.
The command functions were made runtime-generic and a Tauri mock-webview test now invokes
`media_import_audio`, `media_import_video`, and `import_openwhispr` by their IPC names. An existing
ungranted canary is refused by all three; one granted invalid audio path reaches the later sidecar
error twice, proving that failure does not consume the session-lifetime grant.

Keeping a devtools-console simulation as the only boundary check was rejected because this part is
deterministic and repeatable in-process. Enabling Tauri's test runtime in production was also
rejected. It sits behind `tauri-test`, and Windows test executables get a Common Controls v6
manifest while the production build retains Tauri's original manifest.

The boundary of the evidence matters. The test hand-builds the three-command handler list and the
feature is not exercised by the normal workspace command; KNEG-147 tracks enforcement and handler
drift. KNEG-108 remains open for the real OS picker, renderer retry and lossy-path observations.

### An unnamed failure earns a frozen hunt, not a story (KNEG-141; no product commit)

One workspace run failed once while its tree was being edited, without preserving the test name;
eight immediate reruns were clean. It was not dismissed because KNEG-88's similarly rare failure
had exposed a real vacuous credential test. It was also not attributed to concurrent rebuilding,
because that explanation was plausible and unmeasured.

The settling run used a locked detached worktree at `2a5af33` and a dedicated target. A full locked
workspace baseline ran first because the hunt harness's internal control exercises only its first
discovered binary. The frozen 400-round run then executed 36 binaries 14,400 times across thread
counts 1, 2, 4, 8 and 16, with zero failures, a passing control and unchanged binary fingerprints.
The result is **not reproduced at depth 400**. It bounds how common the failure can be; it does not
prove there is no flake. Ignored network, model, real-server and hardware tests were outside it.

### Commit-to-decision index

This index is the coverage check for the landing range; the sections above are the record.

| Commit | Decision recorded under |
| --- | --- |
| `dac5f22` | KNEG-138 — support docs report the implementation, not candidate mechanisms |
| `d2618c5` | KNEG-140 — deferrals carry repository-readable interface evidence |
| `c30e1cc` | KNEG-92 — a host-dependent SSRF probe makes narrow, repeatable claims |
| `0c81f65` | KNEG-134 — offers transition with calls rather than client processes |
| `8f223e6` | KNEG-136 — canonical note content is rendered apart from transcript preview |
| `de009d9` | KNEG-133 — saved notes retain source-delivery observations |
| `d5f2667` | KNEG-135 — anonymous cues do not invent a speaker identity |
| `97f166e` | KNEG-139 — the unused, untruthful union report is deleted |
| `e1041f2` | KNEG-132 — local streaming is owned by generation-bound leases |
| `9aeb4d5` | KNEG-52 — successful scheduled reconnects are visible and distinct from gaps |
| `7153ee1` | KNEG-137 — freshness coverage uses a cross-platform synthetic catalogue |
| `c6d7450` | KNEG-44 — Windows placement uses the real work area; visual proof remains open |
| `5848ff6` | KNEG-143 — explicit phases and generations serialize meeting completion |
| `4d0ac15` | KNEG-144 — streaming becomes idle before independent offline processing |
| `b5ab930` | KNEG-145 — quiet outcomes retain completed reconnect evidence |
| `d58be7b` | KNEG-146 — CLI and MCP share live discovery-file evidence |
| `2a5af33` | KNEG-108 — import commands are exercised through mock IPC; picker proof remains open |

---

## 2026-09-01 (KNEG-131) — three tests had been green on macOS for weeks by checking nothing

KNEG-117 found the shape and hardened two instances of it: **an assertion that something is absent,
checked against a resource that may not have been fully written.** This is the same search run over
the tests the last wave added. The interesting half is not the seven sites that were hardened; it is
that the worst instance was not that shape at all.

### The arithmetic first, because the issue's was wrong

The issue says ~190 new tests. Measured three ways — diff hunks, and `git grep -c '#\[test\]'` at
each end of `aa3748a..bcc57f8`:

**182 gross, 54 of them relocations, 128 genuinely new, +128 net** (1531 → 1659). The 54 are the
`meeting.rs` split: 26 to `config.rs`, 19 to `recorder.rs`, 7 to `watcher.rs`, 2 to `notes.rs`, every
one name-for-name. `notes.rs` is the only one of the four that also gained tests — 8 of its 10 were
written. Planning's own correction (185 / ~131 / +129) was closer and still wrong.

The issue also says to search TypeScript with `expect().not`. **There is no TypeScript test suite.**
The four `tools/**/*.test.mjs` files use `node:assert`, and the wave touched one of them.

### Four buckets, 58 sites

The sweep matched eleven negative-assertion spellings against the 128 new test bodies: 54 hits, plus
`diarization.rs:662` which the pattern cannot see, plus two from a separate early-return scan, plus
`local_model.rs:1179`, which carries no negative token at all and is the worst of them.

| | |
| --- | --- |
| **fine** — a positive control in the same test | **37** |
| **false positive of the pattern** | **13** |
| **real** — no control, and no sibling the same mutation kills | **4** |
| **weak** — no control, but a sibling kills the same mutation | **4** |

Reporting all four matters more than reporting the seven fixes. Last time seventeen candidates gave
ten fine, five false positives and two real; a report that lists only what it found cannot be
audited for whether the search was any good.

The thirteen false positives are three sub-shapes, worth naming because a rerun produces them again:
**`assert_ne!` used as a positive distinctness claim** (5), **`Vec::new()` in input construction or as
an accumulator, never in an assertion** (5), and **a literal `0` that is a measured value rather than
an absence** (3 — `nanos: 0`, `speaker == 0`).

### The one that was live rather than latent

`config/sidecars.json` marks whisper `"availability": "not-published"` on **both** macOS targets.
`.github/workflows/ci.yml` runs `macos-latest`. And three tests in `local_model.rs` are about
`sidecar_freshness`, whose first act is to resolve that asset:

- `:1191` and `:1211` opened `let Ok((_, asset)) = catalog.resolve(SIDECAR) else { return; };`.
  On macOS they **executed zero assertions and reported green.**
- `:1179` asserts `NotInstalled` against an empty directory. `sidecar_freshness` reaches
  `NotInstalled` by two roads — no published asset, or the search path finding nothing — and nothing
  told them apart. Its comment claimed *"the search path this function builds is exercised rather
  than described"*, which on macOS was false.

So `sidecar_freshness` has had **no coverage at all on a third of every CI run** — and it is worse
than three tests going quiet independently, because `:1191` and `:1211` are the only *positive*
controls the function has. Where they vacate the sole survivor is the vacuous one. The cluster
empties together and the suite reads 1664 passing either way.

This is KNEG-88's shape with an extra property that makes it worse. There, the resource that might
not have been written was a file. Here it is *the platform's published asset*, and CI has been
reporting green about its absence for weeks on a machine nobody watches.

### The convention that comes out of it: a skipped test says it skipped

The precedent was already in the tree, and the asymmetry is the argument. `real_install.rs`, written
the same week by the same hand, also returns early where whisper is unpublished — and it
`println!`s `"skipped: {err}"` first. Three tests, one road, one of them admitting to it.

`published_asset_or_skip` now does both things for all three: it asserts the one claim that *is* true
with no published asset — `NotInstalled`, the honest answer when nothing is pinned — and it prints
that it took that road. Zero assertions becomes one, and the one is checkable.

**It does not give `sidecar_freshness` real macOS coverage.** That needs a published macOS asset or a
fake catalog, and inventing either at the tail of this task would be building a second thing to keep
in step. The hole is now audible, and filed rather than fixed.

### The blind spots, which are the durable part

Two are known now, and they are a fact about the **method** rather than about these tests. The next
person runs this search from here rather than from the issue.

- **`vec![None]`.** `diarization.rs:662` reads
  `assert_eq!(assign(&turns, &[(18.0, 21.0)]), vec![None])`. A `None` *inside* a `vec![]` matches
  neither `assert_eq!(…, None)` nor `.is_none()`. It is a real site — an empty `turns` answers `None`
  for every span there is — and the grep cannot see it. It was found by hand.
- **The multi-line `assert_eq!`**, already recorded by KNEG-117, and still true.

Both are the same failure: the pattern matches *spellings* of absence, and absence has more spellings
than the list has entries. `Some(_) => …` is the third one waiting to be found. So the honest
statement about this search is the one the four-hundred-round flake hunt had to make about itself two
entries up — **it generates candidates, it does not prove there are none.** The difference is that
this one costs minutes.

### The two candidates that were dropped, and why

A search that reports only its hits cannot be audited, so both rejections are recorded.

**`diarization.rs:563`, `a_silent_recording_is_no_turns_rather_than_a_failure`.** Planning called it
Tier 1. It is not the shape. `recorded_silence()` is a `&str` built from two literals in the same
file, and a source literal cannot fail to be written; more to the point, the emptiness **is** the
subject, so there is no artefact for a control to assert. This is KNEG-117's own "a test whose whole
subject is that nothing happened" class. The discriminator is worth more than the fix would have
been: **the shape needs a resource that may not have been fully written, not merely an absence.**

**`meeting/watcher.rs:170`.** Out of scope — it is one of the 54 relocations, so it is not new code.
And `:220` one screen away already asserts the same `is_none()` for a client that is merely open, and
then the `is_some()` when the call starts. The control exists, in a different test.

### The seven, and the mutation that kills each

Every one was mutated by hand and each mutation checked for having changed behaviour — the record of
two mutations out of ten that mutated nothing is why that second step exists.

| site | control added | mutation that turns it red |
| --- | --- | --- |
| `local_model.rs` ×3 | `published_asset_or_skip` asserts, and prints | macOS `Target::current`, then the no-asset arm → `Current` |
| `local_model.rs:1179` | the answer must change once the executable is placed | `SearchPath.downloaded` → `root.join("nope")` |
| `hotkey.rs:1581` | a `Control+Alt` binding in the same vector | `prefix_cautions` → `Vec::new()` |
| `diarization.rs:715` | the list must carry `--clustering.cluster-threshold=` | `build_args` → `Vec::new()` |
| `diarization.rs:662` | the turn on the far side of the hole | `interpret` → `Ok(Vec::new())` |
| `notes.rs:312` | the segments it was discarding | `labelled` → `(Vec::new(), None)` |

`hotkey.rs:1581` is the one with no sentinel anywhere else. Its two `.is_empty()` negatives are true
of a `Binding::from_stored` that read `Mouse4` as an accelerator neither function looks at — and
nothing in the tree pins `from_stored` on a mouse spelling, because the neighbouring tests all go
through `classify` instead.

### Two mutations proved nothing, and one of them was the harness

The rule that a mutation must be checked for having changed behaviour earned its keep twice.

**`prefix_cautions`' `ModifierOnly` guard is belt-and-braces.** Deleting it looks like it should let
a mouse binding collect a chord caution. It does not: `Chord::parse("Mouse4")` fails on its own
account — `key_of` does not know the spelling, and a chord of one is `TooShort` either way — so the
very next `let Ok(chord) = ... else { continue };` skips it regardless. Two independent guards, and
no single-line edit defeats both. That is the same shape as the `chunks_exact(2)` non-mutation
recorded for `nemotron_socket`'s `samples`, and it is now named in the test's own doc comment so the
next person does not spend the same twenty minutes. The mutation that *is* real for that test is
`prefix_cautions → Vec::new()`, and it is worth more anyway: **the old test passed under it.**

**And the mutation harness lied once.** Restoring a mutated file with `shutil.copy2` preserves its
mtime, so the restore was invisible to cargo and a stale binary went on running. The visible symptom
was a mutation that "survived" — `SearchPath.downloaded` pointed at a directory that does not exist
and every test stayed green. The actual state was a macOS-simulating build from two mutations earlier
still sitting in `target/`, so the tests were taking the skip road and reporting it. Re-run against a
real rebuild, that mutation kills all three.

It is the flake hunt's lesson in miniature — *a run whose binaries changed underneath it is void* —
and it is worth writing down because it is the failure mode a hand mutation is most exposed to: there
is no harness to notice, and a green result reads as a weak test rather than as no test at all. The
restore now touches the file.

### Found and not fixed

**`diarization_models.rs:278`** is weak — `model_path → None` is caught by three siblings in the same
module. **`real_install.rs`'s early return** stays: it is `#[ignore]`d, and it is the precedent the
convention above is built from rather than a defect.

And the wave had already fixed one instance of this class by hand without naming it.
`pin.test.mjs`'s `assert.equal(targets.length, 4)` became a sorted list of ids, on the grounds that
*"a count cannot tell a model that was replaced from one that is still there."* That is this issue's
finding, arrived at independently a week earlier — some evidence the shape is real, and some that
nobody was looking for it systematically.

No production behaviour changed. Nothing here was vacuous because the code was wrong; every one was
vacuous because of what the test did or did not say.
---

## 2026-09-01 (KNEG-129) — a table that overstated a capability, and two sentences that invented one

Three sentences that were true when they were written, and one rename. Nothing here changes
behaviour, and deliberately not: **when a modifier-only chord should fire is KNEG-115 and it is
still open.**

### `is_usable` had drifted, and the codebase already knew

`Binding::is_usable` said *"Whether this action has at least one working hotkey"* and computed
`!self.registrable().is_empty()`. On Windows that is false twice over: a `ModifierOnly` chord and a
`MouseButton` are both unregistrable by construction and both fire through the low-level hook.
`Accelerator::explain` says so on the screen in as many words — *"It still works"*, and *"It works,
and the click is not swallowed"* — and `Accelerator::is_registrable` had the honest wording next
door the whole time: *"Whether `tauri-plugin-global-shortcut` can register this today."* The drift
was confined to one method and one field. It is `has_registrable` now, which pairs with the
`registrable()` immediately above it.

**No user-visible string changed.** `Dictation.tsx` renders `bindings`, `unhandled`, `conflicts` and
`cautions`, and has never read the field this issue is about.

### The field is worse than its name, and the rename says so rather than hiding it

`HotkeyReport::unusable` is the union of *no registrable accelerator* and *no handler*, which are
two unrelated properties. The first stopped meaning "does not work" the moment a hooked platform
existed — on the shipped default, dictation is in that set and it **fires**. The second is the
opposite shape: chat agent's `Control+Shift+Space` is a faultless registrable accelerator and it is
the *action* that has nowhere to go. Neither half implies the other and the union implies neither,
so no short name for it can be true.

It is `unregistrable_or_unhandled` now. The clumsiness is the finding rather than a cost to be
minimised: **a field whose only truthful name is a conjunction is a field that should not exist**,
and this one has no consumer at all — nothing in Rust outside its own tests, nothing in
`apps/desktop/src`. Renaming it stops it lying; deleting it is a separate decision and is filed
rather than taken here. `unhandled` already carries the reason and
`RegistrationReport::is_live` already carries the outcome.

The 2026-08-26 and 2026-08-31 entries below still call it `unusable`. They are dated records of what
was true then and are left alone; rewriting them to use a name that did not exist yet would be its
own small dishonesty.

### `PLATFORM_SUPPORT.md` was wrong eight times more than the issue thought

The issue named two false cells. Against `keyhook::support()`, which returns `Unsupported` for every
target that is not Windows, there were **sixteen** — five macOS, four X11, three Wayland
modifier-only, and the whole push-to-talk row on five platforms — plus three registration mechanisms
(`gsettings + D-Bus`, `KGlobalAccel`, `hyprctl`) that appear nowhere in the repository, and one
Windows cell, `native hook per key`, that contradicted line 426 of its own section eight lines
further down. Line 426 names one-hook-per-key as the upstream design this project deliberately did
not copy.

**But the ranking is the transferable part, and it is not the count.** A cell overstating a
capability is a table being generous. A sentence describing behaviour is a different failure, and
this section had two:

- *"On X11 and GNOME the effective default is adjusted because modifier-only combinations do not
  work there."* No such adjustment has ever existed. `default_accelerator` is a bare `match` with no
  conditional compilation anywhere near it — `grep -n "cfg(target_os"` over `hotkey.rs` and
  `shortcuts.rs` returns nothing — and `nothing_ships_holding_by_default` pins the value. Every
  platform ships `Control+Super`. This one invents a behaviour.
- *"Push-to-talk on Linux needs read access to `/dev/input`; without it the app reports the
  limitation and falls back to toggle mode rather than silently failing."* **This is the worst thing
  in the section and nobody had noticed it.** There is no `/dev/input` reader in this repository —
  zero matches — and nothing falls back to toggle mode; `hotkey.<action>.mode` is a stored per-action
  setting and no code consults the platform when reading it. It invents *two* behaviours, and both
  of them are the careful, self-aware engineering the rest of the document is genuinely full of,
  which is exactly why it reads as true.

A capability cell that is too generous costs a reader an expectation. A sentence like the second one
costs them a belief that the problem was already thought about.

### And one stale reason, folded in

`commands.rs` built an empty speaker map under *"which nothing writes yet because there is no
diarisation."* There is diarisation now, and the **behaviour is right and unchanged** — the map is
empty because nothing renames a speaker, not because nothing diarises. `meeting::notes` writes
`speaker_0` with the placeholder `Speaker 1`, `transcript::speaker_name` renders it from the segment
alone, and what the table would add is a name a person typed, which no screen offers. Only the
reason was false.

---

## 2026-09-01 (KNEG-73) — the deferral was narrowed, not dissolved, and the gate still cannot tell

`search:semantic` made four checkable claims and **two were false on their face**:

| claim | verdict |
| --- | --- |
| `"interface": "notes_core::search::SemanticIndex"` | **Never existed.** `crates/notes-core/src` is `lib.rs`, `notes.rs`, `transcript.rs`; the name appears nowhere in the tree but in this manifest |
| `"degradation": "the UI hides semantic ranking rather than failing"` | **False.** Zero occurrences of `semantic` in `apps/desktop/src`. Nothing is hidden, nothing was built, and `SearchHit` has no score field to rank by |
| ONNX Runtime | **Already in the tree**, as `onnxruntime.dll` inside the pinned sherpa archive — the same discovery that collapsed diarization's identical claim the day before |
| the `ort` crate | **Not required.** `kw_meeting_core::diarization` drives an ONNX model with no `ort` in `Cargo.lock`, by shelling out to a binary that links the runtime itself |
| Qdrant, MiniLM | **Genuinely absent**, and the deferral survives on these two alone |

So it **stays deferred** and nothing was built — no sidecar, no embedding path, no `search` module.
What changed is that the entry now rests on the one argument that holds rather than on three, and
says which parts are measured and which are not.

### The instruction was to delete the deferral block, and that turned out to be impossible

The plan said to correct this the way the diarization entries were corrected: delete the `deferral`
block, move the truth into `note`. That could not be done. `verify-parity.mjs` fails
`incomplete-deferral` when a `temporarily-deferred` entry has no block, and there is no vocabulary
term for "deferred without one". Diarization could delete its block **because its status changed to
built** — that is what made it the model, and it is precisely the part that does not transfer to an
entry that is still deferred. So every field of the block was corrected in place instead.

Worth writing down because the mistake is a natural one: *"correct it the way that one was
corrected"* silently assumes the two entries are in the same state, and these two were in opposite
states.

### The general defect, now with a second instance

`verify-parity.mjs` checks that a deferred entry **has** `why`, `dependencies`, `interface` and
`expectedPhase`. Five existence checks, no type check, no resolution of `interface` against the
source tree, and no way at all to ask whether any of it is still true. That is how this entry named
a nonexistent module for months, and it is the same lesson the KNEG-123 entry drew one day earlier —
*"a deferral block ages exactly like a status claim and nothing gates it."* One instance is an
anecdote; two in two days is the gate's shape.

`search:sqlite-fts` was stale in the same pass, in a smaller way: `"backend": "crates/storage"` named
where the FTS5 table is declared rather than where the query runs, which is
`kw_notes_core::notes::search`.

---

## 2026-09-01 (KNEG-76) — write-only ownership, and a rule that was exact and unwritten

Five orphan tables were really **eight** — `speaker_profiles`, `speaker_mappings` and
`note_speaker_embeddings` are in the same state — and *"touched only by the importer"* was false for
four of them. All eight are asserted to exist by a schema test; `agent_messages` is the subject of
the foreign-key test and `speaker_mappings` of the cascade test; four are named to the user in a
shipped sentence on `Notes > Upload`; and `contacts` is cited **normatively** by two diarization
modules as a thing they deliberately do not reach for. The honest phrase is **write-only
ownership**: the importer writes them, tests and comments depend on them, nothing reads them back.

Two decisions recorded rather than deferred a fourth time. **`snippets` stays** — it is not inert,
the importer copies it and a shipped sentence promises the user it will, so dropping it discards
real data to save a five-column table. And **`speaker_mappings` has a candidate owner it did not
have a week ago**: diarization produces `Speaker 1`, `speaker_name` already prefers a mapping over
the placeholder, and that table is where a rename to a person would live. The owner is named and
nothing was built.

### The best thing in this issue was not in the issue

`contacts` is in `COPY_PLAN` and not in `MUST_BE_EMPTY`, which looked like an oversight worth a
sentence. Checking all sixteen tables against the schema turned it into a rule: **`MUST_BE_EMPTY` is
exactly the `COPY_PLAN` tables declared `INTEGER PRIMARY KEY AUTOINCREMENT`, with no exception in
either direction.** The list guards one risk — the importer preserves row ids, so a non-empty target
could collide — and every table it omits is keyed by something SQLite did not hand out: `contacts`
by `email`, the two speaker child tables by `(note_id, speaker_id)`, the four calendar tables by a
provider-supplied `TEXT` id.

Exact, load-bearing, and **written down nowhere**, which made it a coincidence waiting for whoever
added the next table to either list. It is now on `MUST_BE_EMPTY` as prose and pinned by
`must_be_empty_is_exactly_the_autoincrement_tables`, which reads the live schema rather than a
second hand-written list — a test that restates the nine names proves only that someone typed them
twice. Mutated both ways before being believed: adding `contacts` to the list and removing
`snippets` from it each turn it red.

**No migration**, and that is the shape of the closing rather than a limitation of it. There is one
migration file and `migrations_are_idempotent_across_reopens` asserts `applied == 1`.
---

## 2026-09-01 (KNEG-128) — four installers wrote the record and one screen read it

`kw_sidecar::install` writes `.kw-install.json` into every sidecar directory it promotes, naming the
digest of the archive the files came out of. That landed with KNEG-113 earlier the same day, and it
landed for all of them: four modules install through that function. **One read it back.**

`local_llm.rs`, `local_asr.rs`, `diarization.rs` and `media.rs` all had the evidence sitting beside
their binaries and none of them looked, so each went on claiming *Installed* — a fact about a path —
while the binary fell behind the manifest. That is the exact state KNEG-113 was written to end, left
standing in four places by the change that ended it in the fifth.

Two are fixed here, llama.cpp and sherpa. ffmpeg and yt-dlp stay out: a different status shape,
neither observed stale, and widening would be the speculative reach that issue's own argument for
being Low warns against.

### The exhaustiveness guard went in first, and that ordering was the point

`freshnessLabel` returns `string | undefined`, so falling off the end of its switch was legal. A
fifth `SidecarFreshness` variant would have compiled without a murmur and rendered **no sentence at
all**, and both call sites compare the tag with a bare `===`, which `tsc` cannot check either.

Measured rather than argued, in both directions: a sixth variant added to `ipc-types.ts` by hand
passed `tsc --noEmit` cleanly before the guard and fails with `Type '{ state: "withdrawn"; ... }' is
not assignable to type 'never'` after it. Same defect `meetingIsLive` records being bitten by when
`stalled` arrived for KNEG-116 — *"both screens compiled without a murmur, and answered no"* — and
the same `never` guard closes it.

It went in **before** the call sites, because this issue takes that function from one screen to
three. Fixing it afterwards would have tripled the silent-failure surface first and then asked
somebody to notice.

### llama.cpp: one call for two answers, and a trap that had nothing to do with freshness

`local_llm_status` resolved the asset, located the installation and **threw the `Installation` away**
to keep a bare `bool`. `server_state` replaces the chain and returns both answers from one
`sidecar_freshness`, so `server_installed` is a reading of the freshness rather than a second
question — the disagreement `local_model_status` is arranged to prevent.

`RefreshOutcome` is **shared**, not copied. `ipc_types` asserts that no two Rust types render to the
same TypeScript name, so a second one would have been a failing test rather than a duplicate nobody
noticed; the two refreshes answer the same three questions, so sharing was the right resolution.
`Restart` and `refresh_failure` widened to `pub(crate)` with it.

The refresh reads the running model through `running_model()` and never `LocalEndpoint::port`, which
records a use and holds the idle clock open — the same choice `local_llm_status` makes and for the
same reason.

**And then the thing that was not in the issue.** `local_llm_start` armed the idle watcher;
`LocalLlm::start_model` did not. A refresh that restarts through `start_model` and stops there brings
the server back with **nothing left to ever stop it** — six gigabytes resident until the application
exits, which is worse than any staleness this issue was filed about, and nothing in the tree would
have caught it. Found by reading the start path before copying it, not by a failure.

Fixed two ways, and the split matters. `start_and_watch` is now the only way the ordinary path
reaches a running server, so the pairing is structural. The refresh consults
`must_arm_idle_watcher`, which is pure and tested in both directions — `Restarted` must arm, and
`NothingWasRunning` and `Failed` must not, because a watcher over a server that is not running is a
task spawned to discover that on its first tick. What no test can do is observe a
`tauri::async_runtime::spawn`; that half is held by construction.

### sherpa: the fix is worth more than the feature, and the button is declined

`installed_cli()` hand-built `cli_root()/sherpa/<exe>` and never consulted the catalogue, so
`cli_installed` and any freshness reading were two independent answers to one question. Both now go
through `locate` against the published asset. It is **not** a live bug — all five published targets
ship `.../bin/sherpa-onnx-offline`, so the two spellings agree today — and that is precisely the
condition under which this kind of duplication survives until it does not.

`resolve_id` is reached from `dictation.rs` and `media.rs` through a bare `Selection`, so threading a
`Catalog` to it would mean threading one through `DictationRuntime` and `MediaImportRuntime` as well.
`installed_cli()` parses the shipped catalogue itself instead: an embedded-string `from_str` on a
path that is about to spawn a process and transcribe a WAV, with `LocalAsr::new` having already
proved at startup that it parses.

**No refresh button, and the reason is the streaming server's lifecycle rather than the archive.**
`meeting.rs:656` is the only caller of `SherpaStream::start` and **nothing anywhere calls
`SherpaStream::stop`** — the only stop is the one `start` performs on itself when switching models.
So a running streaming server means *a meeting has happened this session*, not *a meeting is
happening now*. A refresh would either stop it unconditionally, ending the live transcript of a
meeting in progress from a dictation settings screen that never mentions meetings, or need a
live-meeting guard reaching into a second runtime's state. Neither version is testable — the whole
sequence is reachable only through an `AppHandle`, exactly as whisper's button is, and that button
has still never been pressed.

So the screen reports the staleness and says plainly that it cannot fix it, including that one
archive serves dictation, meetings and speaker separation, and that reinstalling means closing the
application. A screen that reports honestly and cannot act beats a button that is wrong at the worst
possible moment.

Worth recording separately, observed and not chased: if nothing ever calls `SherpaStream::stop`, the
streaming server **outlives every meeting**, holding a 630 MB model from the first meeting until the
process exits. That may be deliberate reuse — `running_on` already argues for keeping a loaded server
between meetings — or it may be the defect llama's five-minute idle timer exists to prevent, one
runtime over. It is outside both issues and it is not guessed at here.

### The mutation that survived

Six mutations for this half; five killed, **one did not**. Replacing `located_cli`'s `locate` call
with a hand-built path to a nonexistent executable left the suite green, because the function reached
for `cli_root()` internally and no test could point it anywhere. That is the `media.rs:1334-1340` line
again, in a function written an hour earlier by someone who had just finished writing about it.

Split into `located_cli_in(catalog, root)` and a one-line wrapper, the same mutation now fails with
`left: None, right: Some(...sherpa-onnx-offline.exe)`. The gap was real and the mutation pass is the
only reason it is not still there.

### What is believed rather than measured

Everything on both screens. The freshness reads are exercised against real directories with the
catalogue's own executable name in them, and `server_state`, `server_progress`,
`must_arm_idle_watcher` and `located_cli_in` are all tested. **Nothing has been pressed.** The
llama refresh's stop-install-restart, whether the restarted server actually idle-stops five minutes
later, and how the sherpa sentence reads on a machine whose runtime really is unrecorded are all
by-hand checks, and they go to Linear rather than being claimed here.

---

## 2026-09-01 (KNEG-130) — the response to the finding destroyed the finding

`local_llm_recheck_model` hashes an installed GGUF against its pinned digest. It is the only thing in
this application that actually proves the bytes of a model, and when it found a file that did not
match, `settle_record` **deleted the record beside it**.

That looks like the safe direction and is not. The reasoning behind the deletion was sound as far as
it went — a record that survived a mismatch is a record that is *wrong*, because it says the length
and the timestamp are what they were at install while the bytes say they are not, and leaving it
would have the screen answer *unchanged since it was installed* about a file just proved otherwise.
The mistake was in what deleting leaves behind.

It leaves `GgufIntegrity::Unrecorded`, which `gguf_check` documents at length as **not an
accusation**: it is the state every GGUF installed before records existed is in, including the
1.28 GB Qwen2.5 on the developer's machine. So a file that had been read in full and refused became
indistinguishable from one nobody had ever looked at.

**And it was worse than a display problem.** `start_model`'s warning matched `GgufIntegrity::Changed`
and nothing else. A failed re-check deleted the record, the row fell to `Unrecorded`, the warning
stopped firing — so the log went quiet on exactly the file the application had just proved was not
the one that was installed. Responding to the finding was what destroyed it. The verdict survived
only as long as the command that produced it, and a restart erased it entirely.

### The verdict goes in the one record

Not a second file beside it. Two files describing one model are two things that can disagree, and
the disagreement would be about whether a model can be trusted.

`SCHEMA` moves 1 → 2 and `InstallRecord` gains a `verdict`: `Passed`, or `Failed` carrying the pair
of digests that disagreed. The digests live in the verdict rather than being read back off the
record's own `sha256`, and that is not duplication — `sha256` records what the *install* pinned and
these record what the *re-check* actually compared. They are the same string today. A pin updated in
the registry after a model was installed is exactly when a person reading the file needs both.

**The precedent is `calendar.rs`, not something invented here.** It already persists negative
verdicts — `SyncOutcome::{Failed, TokenUnavailable}` — and folds them into live status through the
pure `combine_token_status`, whose doc makes the argument this needed: one shape for both, so a
screen can never see a different answer from a check it just ran than from the record read back
later. What is new is only the medium. This is the first negative verdict this application writes to
**a file beside an artefact** rather than into SQLite, and the module doc says so plainly, because
the record is ordinary JSON in a user-writable directory — a place to keep a finding, never a place
to enforce one.

### Where the verdict is read is the whole design

Inside the branch where the two integers already agree, never before it. Both halves are load-bearing
and each has its own test:

- **Only there** is what stops a recorded failure rendering as `UnchangedSinceInstall`. A failed
  re-check writes the file's *current* length and mtime, so the cheap comparison agrees — and reading
  only those two integers would have this application make its strongest positive claim about the one
  file it has proved is wrong.
- **Not before it**, which is the obvious way to write it and the wrong one. A verdict describes the
  bytes it was measured against. Once the length or the timestamp moves, those bytes are gone —
  somebody has reinstalled the model — and the state falls back to `Changed` whatever the verdict
  said. An accusation carried forward over a file that has since been repaired is a screen nobody can
  clear.

`integrity_of` stays pure over two integers and a small enum. Nothing here hashes anything; the
branch is chosen by the *recorded* verdict.

`FailedRecheck` is therefore worth exactly the sentence it carries: the file was read in full and
refused, **and nothing has written to it since**.

### Backward compatibility was the part that could have gone wrong quietly

`read_record` compared `record.schema == SCHEMA`. Bumping the constant with that line in place would
have discarded every record already on disk — every installed model dropping from *unchanged since
it was installed* to *installed, never recorded*, for no reason a user could see. That is the same
overclaim this module exists to prevent, running in reverse.

There are two constants now, `SCHEMA` for what is written and `READABLE_SCHEMAS` for what is
understood, because those are different facts. A schema 1 record has no `verdict` key and
`#[serde(default)]` reads it as `Passed`, which is the correct reading: a record written by an
install is a record of a check that passed.

**Proved against a fixture, not a fresh install.** The test writes the JSON by hand, with no
`verdict` key, against a real file whose length and mtime it names — a record built through
`InstallRecord { .. }` would acquire the field from the struct and prove nothing about what is on
somebody's disk today. Its control is a schema 3 fixture in the same test, so the acceptance is a
decision rather than serde taking whatever it is handed.

### `forget_record` is gone, and its argument is not

Deleted rather than left uncalled. Its reasoning moved into `write_failed_record`'s doc, because the
reasoning was never "forget it" — it was *never let the screen say unchanged about this file* — and
writing the verdict satisfies that better than deleting did.

The failed record writes `verified_by: nothing`. Nothing about those bytes was verified; the last
thing that looked at them refused them. Carrying the install's old strength forward would put this
file's strongest word beside its worst verdict.

### The one assertion that carries the argument, and the gate that actually guards it

`start_model`'s warning was the reason this mattered, so the branch had to become reachable.
`load_warning(&GgufIntegrity) -> Option<String>` is pure and tested over all five states: `Changed`
and `FailedRecheck` speak, and `UnchangedSinceInstall`, `Unrecorded` and `NotInstalled` are silent.
Both directions are asserted, because only one of them is the defect and the other is the noise
fixing it would create — a warning that fires for every `Unrecorded` model on disk is a warning
nobody reads.

The cost is honest and small: the structured `recorded_bytes`/`bytes` tracing fields become part of
the message text. A branch nothing can reach is worth less than two log fields.

**What that test does not prove is that `start_model` still calls it**, and this is worth recording
because it is the interesting half. Mutating `load_warning`'s body proves the function; it says
nothing about the call. What catches a deleted call site is not a test at all — `load_warning` is
private, so removing its only caller makes it dead code and `clippy --workspace --all-targets -D
warnings` fails the build. Verified by doing it. The gate is the guard here, not the suite, and those
are different claims.

### What is believed rather than measured

The five states were exercised against real files in a temporary directory, and the failed verdict
was written, read back, cleared by a passing re-check, and invalidated by a subsequent write. **No
real GGUF has been through this.** `local_llm_recheck_model` had never been run before this change
and still has not been: its verdict and its record-settling are tested as pure functions and against
small real files, and the command that wires them to `spawn_blocking` and the registry is the
untestable edge. The first genuine 1.28 GB hash, and the first `failed-recheck` row on a real screen,
are still by-hand checks.

---

## 2026-09-01 (KNEG-117) — the depth that was deferred twice cost two and a half hours

**Run: 400 rounds, 35 binaries, 14,000 runs, thread counts 1/2/4/8/16, control passed, not void,
nothing found.**

That is the run KNEG-117 asked for, and it is the first time the workspace claim rests on anything.

### The estimate was the whole obstacle, and it was wrong

The 2026-08-31 entry deferred this as *"several hours of a machine doing nothing else"*. Nobody had
timed it. `--workspace --rounds 3` takes 66 seconds, so a round is **22 seconds** and four hundred
of them are **two and a half hours**.

Worth recording as a mistake rather than as a measurement: an unmeasured cost estimate deferred a
piece of work twice, and the measurement that dissolved it took one minute. The instinct that says
"this is expensive, do it later" is exactly the one that should be checked with a stopwatch first.

### What the result means, and what it does not

Four hundred rounds is four hundred runs of **each** binary, which is the same exposure KNEG-88's
flake was found at — twice in four hundred runs of `kw-storage`, about 0.5% per run. So this run
matches that confidence for every binary in the workspace, which is precisely what KNEG-117 asked
for and nothing more.

Two ways to state the bound, both honest and neither a verdict:

- **Against a flake as common as the one already found:** 1 — 0.995^400 = **86%**. A flake at that
  rate probably would have shown. It also might not have; fourteen times in a hundred it hides.
- **Rule of three**, for a binary with zero failures in four hundred runs: the 95% upper bound on
  its per-run failure rate is 3/400 = **0.75%**.

Note what the second one says. KNEG-88's flake was 0.5% per run, which sits **below** that bound —
so a flake exactly as common as the one this project has already met could still be sitting in any
of these thirty-five binaries. The run raises the floor; it does not clear the room.

### Two things that make the number mean anything

**It is not void.** The tool refuses to report a run whose test binaries changed underneath it
(`2ad9ea2`), because its first workspace run reported a real test failing nine times out of thirty
and that was a Rust type being edited in another window. The tree sat at `7b7ebfd` untouched for
the whole run, and the completion line says so.

**The control passed**, which is the only reason a clean report is allowed at all — the first
version of this tool reported 100% failures for every thread count including the control, because
a trailing carriage return meant nothing was ever executed. A harness that fails everything is
measuring itself, and one that passes everything for the same class of reason would have been read
as a clean result.

### And one banked earlier the same day

`kw-meeting-core` alone, 400 rounds, 1,200 runs, three binaries, clean and not void — run while
three other branches were still moving, because it was the one crate none of them touched and the
one that had just gained `diarization`, `diarization_models`, `nemotron` and `nemotron_socket`.
Subsumed by the workspace run above, and worth recording as a thing that could be done while the
rest of the tree was unavailable rather than waited on.

### Still not done

The **search** half of KNEG-117 does not need repeating — seventeen candidate sites were read on
2026-08-31 and the two real ones hardened. But it was a search over the tests that existed then.
Roughly 190 tests have been written since, across six issues, and **none of them has been read for
the absent-assertion shape**. The loop cannot find that defect; only the search can.

---

## 2026-09-01 (KNEG-123, KNEG-124) — a deferral block that was wrong three times over

Diarization had sat `temporarily-deferred` since before the build plan began, under a `deferral`
block naming three dependencies. **All three were wrong**, and the cost of not checking was a
feature deferred for months that took a day.

- `ort` (ONNX Runtime): the sherpa CLI links it itself.
- a `sherpa-onnx-diarize` sidecar: the pinned sherpa archive — the one already installed on this
  machine for Parakeet — ships `sherpa-onnx-offline-speaker-diarization.exe` beside the offline
  transcription CLI.
- `silero_vad.onnx`: the pyannote segmentation model does its own voice-activity detection.

The lesson is not "check dependencies". It is that **a deferral block ages exactly like a status
claim and nothing gates it.** `verify-parity.mjs` checks that a deferred entry *has* a reason; it
has no way to check the reason is still true, and this one had been false since whenever the sherpa
archive gained that binary. The entry was corrected in place, not annotated.

### Five measurements, each of which changed the code

Nothing here is in the CLI's `--help`.

| measured | what it changed |
| --- | --- |
| A failure and a recording nobody spoke in produce **byte-identical stdout** | `interpret` takes the exit status. This is the KNEG-38 shape — "capture broken" and "the far end was quiet" looking the same — and there is a test that fails if the status is dropped. |
| Labels are cluster indices and **not dense from zero**: the one-speaker fixture returned `speaker_01` | Read straight through, the only person in the room is called "Speaker 2". `interpret` renumbers by first appearance. |
| Turns overlap, and **one can nest wholly inside another** | Overlapped seconds alone make a nested voice unreachable for every span there is. `assign` needed a second rule. |
| `--clustering.num-clusters=4` asked for four and **produced three** | Never passed. It is a hint to the clusterer, and a meeting does not know its own attendance. |
| 16 kHz is a **refusal, not a resample** | Meeting recordings are already written at 16 kHz, so nothing converts — but an imported file need not be. |

### The control cost one extra download and changed what the feature claims

The first run paired the pinned **English** CAM++ embedding model with the release's **Chinese**
four-speaker reference and returned three voices, one of them swallowing ten seconds belonging to
two other people. That looked like a mediocre result. Re-run with the language-matched Chinese
embedding model, the same audio through the same segmentation model returned four, with different
boundaries.

So the pipeline is fine and **the embedding model is language-sensitive where the segmentation
model is not.** Without the control this would have shipped as "diarization works, a bit roughly".
With it, the limit is named: English is the measured case, and the screen says so rather than
leaving a Swedish meeting's bad speaker turns to be blamed on the feature in general.

### A test that was wrong, and the rule that was wronger

`assign` scored turns by overlapped seconds and took the highest. A test asserted the interrupter
won a span that was mostly theirs, and it failed — 0.45 s each, a tie, and the tie-break gave it
to the earlier turn.

The tempting fix is to change the expectation. The real finding is worse than the test: in the
recorded run `13.025 -- 13.514 speaker_01` lies **wholly inside** `11.455 -- 14.037 speaker_00`, so
the outer turn ties or wins for *every span there is* and the inner voice can never be named. Not a
tie — **a voice unreachable by construction.** The rule gained a second criterion: on equal
overlap, the turn with more of *itself* inside the span wins. 92% of one against 17% of the other
is not a coin toss.

### `assign` is invented, and says so

`docs/PORTING_MATRIX.md` names upstream's `diarizationPolicy.js` (63 lines) as the thing to port.
**That file is not in this repository** — only its line count is. Writing "ported" over a rule
reasoned out from scratch would be exactly the claim these documents exist to prevent, so the
module says **invented** and the rule stands on its tests rather than on upstream's authority.

### The consumer, and a comment that was true when written

`transcribe_whole` accepted `Inference::Timed { text, .. }` and threw the segments away, under a
comment saying this pass "is not asked for timings". True when written, and the reason there was
nothing for a speaker label to attach to. It keeps them now, and `Text` — which a whisper server
started with `--no-timestamps` still returns — remains an ordinary state that the note describes
rather than a failure.

**The note only ever speaks up when the result differs from what the setting asked for.** Labels
that worked add no sentence: they are visible in the note. Labels that were asked for and did not
happen add one, because an unlabelled note reads as a meeting with one speaker in it. Six tests
cover that asymmetry, including the one that distinguishes *the step did not run* from *the step
ran and attributed nothing* — same segments, two different sentences.

### What it costs, said on the screen

Real-time factor 0.081, measured. A one-hour meeting adds roughly five minutes to *Stop and
transcribe*, on top of the transcription pass already there. Off by default, and the screen gives
the figure rather than calling it "a short delay".

### Still not done

**Nobody has recorded two people and checked the turns.** The integration test's control is a
one-speaker fixture, which proves the flags, the exit-status reading and the renumbering end to end
and says nothing about attribution — one voice cannot be confused with another. That is the same
distinction KNEG-84 and KNEG-94 both ended on, and it is not a coincidence: finishing the
measurement is not finishing the feature.
## 2026-09-01 (KNEG-107) — a boolean that described a path, and the third state it could not hold

`local_llm_status` reported `installed: gguf_path(&m.file_name).exists()`. That is a claim about a
**path**, not about a file. The install had hashed the bytes against a pinned SHA-256 and then
nothing looked at them again, so a GGUF corrupted, truncated or replaced months later rendered
identically to one checked five minutes ago — and was loaded without complaint.

The window is specific to these files. They are the largest thing this application writes to disk
(19.8 GB for `qwen3-32b-q4_k_m`), they sit in a user-writable cache directory for months, and a bad
block in one is a far more ordinary event than in a 148 MB whisper model.

### Why the whisper answer was not copied

`kw_transcription_core::models::is_installed` calls `check`, which calls
`kw_sidecar::integrity::verify` — it re-hashes on **every status call**. That is the right answer at
3.1 GB and the wrong one at 19.8: `Settings > Intelligence > Local` would stall for about a minute
per visit. Hashing inside `local_llm_start` instead was considered and rejected on the same
arithmetic, and it is worse there — it makes starting the server feel broken.

So the trade this project already made stands, and it is the *reporting* that changed.

### A record beside the file, and a sentence saying what it is not worth

`gguf_check::write_record` writes `<name>.gguf.checked.json` after the rename, holding the digest
the bytes were hashed against, the exact length, and the modification time. A file whose length and
mtime still agree with that record counts as unchanged since it was installed. Two stat calls and a
small read, against a minute of hashing.

**The sentence that matters is the one about what it does not catch**, and it is in the module doc,
in the type, and on the screen: different bytes written into the same length with the timestamp set
back would still read as unchanged. That is a different threat from the one this closes, and it has
to be said rather than left for a reader to assume the file is authenticated on every load.

The state is therefore called `UnchangedSinceInstall`, not `Verified`. A test asserts that no state
spells itself "verified": two integers agreeing is not a hash, and the weaker word is the point.

### Three states, because two of them used to render alike

`installed: bool` became `integrity: GgufIntegrity`, with four answers:

| state | what it means |
| --- | --- |
| `not-installed` | nothing at the path |
| `unchanged-since-install` | a record, and the length and mtime still agree with it |
| `unrecorded` | the file is there and nothing beside it says what was checked |
| `changed` | a record, and it disagrees |
| `failed-recheck` | a re-hash read the file and refused it, and nothing has written to it since |

The fifth arrived hours later, with KNEG-130 — see that entry. It is listed here rather than left to
be discovered, because the four-state framing above is the thing that made the defect possible.

`unrecorded` is the one the design turns on. **Every GGUF installed before this landed is in it** —
including the 1.28 GB `qwen2.5-1.5b-instruct-q5_k_m.gguf` on the developer's machine right now — and
rendering it as either "verified" or "corrupt" would be the same overclaim in opposite directions.
It gets the neutral treatment `labels.ts` already gives `unknown` everywhere else.

`changed` reports both lengths, so `recordedBytes === bytes` is how the screen tells "something wrote
to this" from "this is the wrong size". A restore from backup moves a timestamp without touching a
byte, and the two deserve different sentences.

### The re-hash is a button, and the button says what it costs

`local_llm_recheck_model` reads the whole file and compares it to the pinned digest — the only thing
that proves the bytes. It returns a `RecheckOutcome` rather than a `Result<(), String>`, because a
file that does not match its digest is a **finding**, not a transport failure, and the two must not
arrive through the same red line.

Two decisions inside it:

- **A mismatch removes the record and keeps the file.** A record that survived a mismatch is a
  record that is wrong — length and mtime unchanged while the bytes are not — which is exactly the
  replacement the cheap check documents itself as unable to see. Left in place it would have the
  screen make the strongest available claim about the worst available file. The weights stay: they
  may be twenty gigabytes somebody chose to keep, and a stale pin here is as likely as rot there.

  **The removal lasted a few hours.** The requirement was right and the remedy was not: deleting the
  record dropped the row to `unrecorded` — the *nothing is known* state, which is not an accusation
  and which every pre-record model reports — and silenced `start_model`'s warning with it, so
  responding to the finding was what destroyed it. A mismatch now **writes** the verdict instead.
  KNEG-130, same day.
- **`nothing-pinned` is its own answer.** Nothing shipped today can reach it, and "there was nothing
  to check" still must not render as "checked, and fine".

### `start_model` warns and does not refuse

One stat, no hashing. A disagreement is logged with both lengths and the load proceeds: a moved
timestamp is a restore as often as it is anything else, and refusing to load a working model on
evidence this deliberately calls weak is a worse failure than the one being guarded against. The
screen is where a person sees it.

### What the mutation pass found

Twenty mutations, and the eighteenth was the useful one. Every three-state mutation was caught —
including the defect itself, an absent record rendering as `UnchangedSinceInstall` — except one:
making every status row report `NotInstalled` survived, because the mapping was inlined in a
`#[tauri::command]` that takes a `State` nothing outside a running application can construct. That
is the `media.rs:1334-1340` line again. Extracting `model_status(provider, dir, model)` moved the
whole mapping to the testable side and left the command holding one call to
`paths::model_cache_dir()`; three further mutations aimed at it were all caught.

A second finding came out of a test rather than the code. Written with `Duration::new(0, 1)`, the
`Mtime` round-trip failed on Windows with "`Mtime { seconds: 0, nanos: 0 }` was produced twice":
`SystemTime` there is a `FILETIME`, which counts in 100 ns ticks, so one nanosecond either side of
the epoch *is* the epoch. A limit of the input rather than of the function — and the same 100 ns
NTFS stores an mtime at, so nothing finer could reach it from a real file.

### What is believed rather than measured

The four states were exercised against real files in a temporary directory: written, recorded,
rewritten at the same length, truncated, and had the record removed, with the answer asserted at
each step. **They have not been exercised against a real model in the real cache directory**, which
needs a person at a machine with a GGUF on it. In particular the *unrecorded* state in the wild —
the installed Qwen2.5 with nothing beside it — is believed to render as `unrecorded` on the strength
of the same code path answering that way for a 4 KB file in a tempdir. Nobody has opened the screen.

`local_llm_recheck_model` itself has never been run: its verdict and its record-settling are tested
as pure functions against real files, and the command that wires them to `spawn_blocking` and the
registry is the untestable edge. The first real 1.28 GB hash is a by-hand check.
## 2026-09-01 (KNEG-64) — two capabilities the table promised, and the default nobody was allowed to change

`docs/PLATFORM_SUPPORT.md`'s global-shortcut table has listed **mouse buttons 4/5** and
**push-to-talk** as things the native hook makes possible since the table was written. Neither was
built. Both are now, and the interesting parts are the three places where the obvious
implementation was wrong.

### The encoding was measured, and the obvious decoder reads zero for every click

`MSLLHOOKSTRUCT::mouseData` carries the X-button number in its **high** word. `SendInput`'s
`MOUSEINPUT::mouseData` carries the same number in its **low** word. Two fields, one name, opposite
halves — and a decoder written from the wrong half finds zero on every press and reports a mouse
with no side buttons, which looks exactly like a mouse with no side buttons.

So `mousehook_probe` measures it rather than reasoning from a header:

```
WM_XBUTTONDOWN mouseData=0x00010000 high word 1     (XBUTTON1, mouse 4)
WM_XBUTTONDOWN mouseData=0x00020000 high word 2     (XBUTTON2, mouse 5)
```

**The control took two attempts, and the first one was worthless.** The first version injected a
zero-pixel mouse move as its "this is not a button" case. Windows filters a zero-pixel move: it
produced no message at all, which is indistinguishable from a hook that is not listening. The
shipped probe moves three pixels right, three back, and turns the wheel one notch — the wheel
because its delta lands in the *same high word* the button number lives in, so it is a case where
the field is non-zero and the answer is still "not a button". If the run reports zero movement
messages it says the control failed and that nothing below that line is evidence.

Phase two then drives the real `KeyHook` and reports `[(0, Press), (0, Release), (1, Press), (1,
Release)]` with zero fires during the control. Two phases because one process can hold one
`WH_MOUSE_LL` hook usefully at a time, and the raw bytes and the shipped decision are different
claims.

### Three of the five buttons are refused, and the refusal is the feature

Left, right and middle cannot be bound. The hook does not swallow the event — the same rule the
keyboard hook has always followed — so binding the left button would start dictation on **every
click in every application** while the click still went through. That is not a limitation to
apologise for on a screen; it is the only correct answer, and `keys::REFUSED_MOUSE_BUTTONS` names
each one so the message can say *which* button rather than "that one".

The two side buttons are not free either, and the difference is why `Accelerator::MouseButton` is a
third variant rather than a `ModifierOnly` with an odd spelling in it. A hooked chord takes nothing
away from anything else. A hooked mouse button leaves `Mouse4` going Back in every browser on the
machine — so the two need different sentences, and an enum variant is how you stop one borrowing
the other's.

### `armed` and `pressed` are one key apart, and sharing them breaks the microphone

Push-to-talk needs `ChordWatcher::key_up` to report a release. The obvious implementation reuses
`armed`, the field that already tracks which chord has fired. It is wrong, and the way it is wrong
is specific:

`armed` is cleared by **any** key going up, including an ordinary one. It has to be — otherwise
holding `Control+Super` and tapping an arrow would never re-arm, which is rule 1. So under a shared
field, `Ctrl+Win` held while an arrow is tapped would report the *arrow's* release as the chord's,
and the real release — the user actually letting go — would find nothing to pair with and report
nothing. Under push-to-talk that is a microphone nobody can close: you let go and the recording
continues.

`pressed` is therefore its own field, cleared only when a key **of the chord** goes up.
`Chord::contains` is the predicate, and
`an_unrelated_key_coming_up_during_a_hold_is_not_the_release` is the test that would have caught the
shared-field version.

`reset` deliberately reports nothing. It is called when the watcher has lost track of the keyboard,
and a caller in that position cannot also claim the key came up; synthesising a release would stop a
dictation on a key the user is still holding, which is worse than the state being recovered from.

### The race that only a short hold reaches — and push-to-talk is made of short holds

The issue's own framing was that press-then-release needs no new runtime method, because
`DictationRuntime::toggle` already branches on state: a press finds `Idle` and starts, a release
finds `Recording` and finishes. That is right about the state machine and wrong about the
concurrency.

`on_hotkey` spawns. `Dictation::start` sets `Recording` **only after the microphone is actually
open**, which on Windows is tens to hundreds of milliseconds of `cpal` work. Two independently
spawned tasks have no order between them, so a release arriving inside that window finds `Idle` and
does one of two wrong things depending on which wrong thing you picked: nothing, leaving the
microphone open with no second half to close it, or `start` again, which is worse.

The fix is not a lock — `tokio`'s mutex is fair among *waiters*, and the two tasks do not reach it
in a defined order. It is that **the hold is one task**: the press starts, waits on a channel
created for that press, and finishes when the key comes up. There is no ordering left to get wrong
because there is only one order. A fresh channel per press rather than a long-lived flag, so a
release belonging to an earlier hold cannot end a later one.

Labelled honestly in the code as **reasoned, not measured**: nothing here has driven two spawned
tasks into that window on purpose. The argument is that the window exists and the design removes it,
which is cheaper than proving how often it is hit.

### What was deliberately not decided

**The shipped default is unchanged.** `hotkey.<action>.mode` ships as `toggle` for all five actions.

Push-to-talk is one of the candidate answers to KNEG-115 — an accidental `Control+Super` on the way
into `Ctrl+Win+Left` brackets a few hundred milliseconds under a hold instead of bracketing
everything the user does before the next accidental press. That makes `Hold` a genuine candidate for
the *default*, and choosing it here would settle an open question as a side effect of adding a
feature, which is with some irony the exact class of failure KNEG-115 describes. So:
`nothing_ships_holding_by_default` is a tripwire test that asserts it, and says in its own comment
that a commit changing it is deciding something that belongs to the repo owner.

### The consequence that is written down rather than discovered

**Push-to-talk makes `InsufficientSpeech` routine rather than rare.** A hold shorter than a syllable
records less than a syllable, the gate refuses to send it — correctly — and the outcome reads
*"Nothing was sent: insufficient speech."* Every mistimed tap ends that way. Somebody who reads that
line as a fault will go looking for a fault that is not there, so it is in `HotkeyMode`'s doc
comment, in `hotkeyModeLabel`'s detail line under the control itself, and in `PLATFORM_SUPPORT.md`.

### What is measured, and what is not

Measured on this machine: the `mouseData` encoding, the mouse hook firing once per press and once
per release for the right index with a live control, and `keyhook_probe` now reporting **two
releases** as well as two presses for two injected chords.

Not measured: the plugin path. Push-to-talk on an ordinary accelerator such as `Control+Shift+D`
routes `ShortcutState::Released` through the same `shortcuts::act`, and nothing in this repository
has run it — reaching it needs a built application with a WebView2 beside it and a person holding a
key. `register_one`'s doc comment says so in those words rather than calling it supported. Also not
measured: any physical side button. Every press in the probe is injected, which is `keyhook_probe`'s
limitation too and is KNEG-47's shape.
## 2026-09-01 (KNEG-113) — the sidecar could be proved to exist and never to be the right one

`kw_sidecar::locate` answers "is there an executable at this path". That is the only question
anything ever asked about an installed sidecar, and it is not the question that matters. The
manifest pins a SHA-256, `install` checks the download against it, and then **the answer is thrown
away**: nothing on disk records which archive the files came from, so from the moment an install
finishes the application can no longer tell its own sidecar from any other.

The consequence was visible on this machine and had been for a week. `sidecars/whisper` dated from
2026-08-25; the pinned archive extracted on 2026-08-31 into `sidecars/whisper.incoming` carried
`bench.exe` and `command.exe` that the installed copy did not. Two directories, one demonstrably
behind the other, and no code path anywhere that would have noticed.

That `.incoming` directory was not incidental either — see the last section.

### Detection first, because replacement without it is a button nobody can aim

Three directions were on the table and the one chosen was the smallest: **make an installed
sidecar's identity knowable.** `install` now writes a `.kw-install.json` into the directory it
promotes, naming the pinned archive's digest, the URL, the upstream repo and release, and when. A
new pure function, `kw_sidecar::record::freshness`, compares that digest against the one this build
pins.

**It is written into the staging directory, not into the install directory.** So it is carried
across by the same `rename` as the files it describes, and there is no window in which a directory
exists without its record or holds a record left over from the extraction before. Written after the
rename instead, a crash between the two steps would leave an install whose record described the one
it replaced — worse than no record, because it reads as a measurement. A test makes the promote fail
at the replace step and asserts the record is already in staging by then.

**What it proves and what it does not**, because the difference is the whole value of writing it
down. It proves this directory came out of the archive with that digest. It does **not** prove the
files are still those bytes: nothing re-hashes an installed executable, and the record is an
ordinary JSON file that anything with write access could rewrite. A staleness check, not a tamper
check.

### Absence is *unknown*, and that is the one judgement in the type

`Freshness` has four states and the fourth is the one that took thought. An install made before this
existed has no record. It is neither current nor stale — nobody measured it — and this machine has
exactly such an install right now, which is what made the temptation concrete:

- Calling it **current** would excuse a binary the pinned archive has demonstrably moved past.
- Calling it **stale** would claim a comparison that never happened, and would have to offer two
  digests when only one exists.

So `Unknown(Unrecorded)` is a first-class answer with a reason attached: no record, an unreadable
record, a record from a schema this build does not understand, or a record naming a different
sidecar. The last two are not defensive padding. A schema number nothing checks is a schema number
that does nothing; and two unrelated digests compare unequal, so without the sidecar-name check a
record copied between directories would report a confident `Stale` built on a comparison of two
things that were never comparable.

The screen says it in those words too. `Settings > Transcription > Local` had one claim about the
server binary — *Installed* — which stayed true while the binary fell behind. It now carries the
freshness sentence under it, and an **Update the server binary** button whenever the answer is not
`current`.

### Refresh is stop, replace, restart — and the alternative was measured before it was rejected

The application owns the process, so it can put the server down for the length of the install and
bring it back. `local_server_refresh` reads the running model *before* stopping (the stop clears
it), installs, and starts it again either way — a refused download must not leave someone whose
dictation was working a moment ago with nothing and no explanation. `refresh_failure` is a pure
function precisely so that second half is testable: "your download failed" and "your download failed
and dictation is now down" are different sentences and the user needs the right one.

The alternative was rename-aside: move the running install out of the way, unpack over the vacated
name, clean up later. It was rejected on a measurement, not a preference.
`crates/sidecar/examples/running_exe_lock_probe.rs`, run on this machine on **2026-09-01**:

```text
control  remove a directory whose exe is not running   Ok
control  rename a directory whose exe is not running   Ok
live     remove a directory whose exe is running       Err os error 5 (Access is denied)
live     rename a directory whose exe is running       Ok
live     remove it after renaming it aside             Err os error 5 (Access is denied)
live     create a new directory at the vacated name    Ok
```

The first four confirm what was recorded on 2026-08-31 by a different session. **The fifth is new
and it is the one that decided this.** The lock is on the mapped image file, not on the path: moving
the directory does not make it deletable. Rename-aside buys a shorter outage and inherits a
directory that cannot be removed until the process ends — which needs a cleanup pass at some later
launch, a `.replaced` name `install` must tolerate finding, and a story for what happens when the
cleanup itself fails. More machinery, for the case where the user has explicitly asked to replace
the thing they are using.

The probe has controls for the reason `kw_storage`'s `native_path_probe` does: that probe's own
first version reported failure for every case including the control. And it refuses to report a case
whose process is not in the process table with its image inside the directory under test — the
discarded 2026-08-31 attempt used `timeout.exe`, which exits at once without a console, and produced
six meaningless passes.

### The permanently stuck install, which existed regardless of any of the above

`install` began with `remove_dir(&staging)?` on a single `{name}.incoming` path. One leftover
directory that would not go away — a file a scanner still had open, a hand-made directory with the
wrong owner — and **every future install of that sidecar failed at the first line, for ever**, with
nothing the user could do from inside the application. It ended with the same call and the same `?`,
so a scanner holding the downloaded `asset` file open turned an install that had already succeeded
into a reported failure.

Both are gone:

- `take_staging` tries up to ten names, `{name}.incoming` then `{name}.incoming.N`, and takes the
  first that was **absent or emptied by this call** — never one it merely managed to write into,
  because whatever a previous attempt left there did not finish verifying and promoting it would put
  unverified bytes where the sidecar goes. Only ten exhausted names are an error, and that error
  carries the operating system's own last words.
- `sweep_staging` runs after a successful promote and is best effort. The user has what they asked
  for; a directory that will not delete is tens of megabytes, not a failure. It also clears whatever
  a previous run stranded, which is how this machine's week-old `whisper.incoming` goes away.

Replacing the *install* directory stays fatal — `rename` cannot land on a directory that is still
there — but it is now `InstallError::InUse` when the refusal looks like a permission problem, which
is the caller's cue and the user's one actionable sentence. A full disk and a running server are not
the same advice, so every non-permission failure stays a plain `Io`.

### What did not land

Nothing re-hashes the installed executable, so a file corrupted or replaced on disk after an install
still reads as whatever the record says. Nothing checks freshness at startup or on a schedule: like
every other download here, a refresh happens because somebody pressed a button.

`local_llm.rs` and `local_asr.rs` install sidecars through the same `kw_sidecar::install` and so get
the record for free, and at the time this was written neither read it. **Both report freshness now**
— KNEG-128, same day, which also found that `diarization.rs` and `media.rs` make four non-readers
rather than two. llama.cpp gained a refresh button with it; sherpa deliberately did not, because the
streaming meeting server runs out of that directory and nothing ever stops it. See that entry.

**The install half is measured; the stop and the restart around it are not.**
`tests/real_install.rs` was run against the real network on 2026-09-01 — not a fixture — and it now
asserts three more things: the record beside a fresh install names the digest the manifest pins,
`freshness` reads `Current` off it, and a reinstall with a junk `whisper.incoming` in the way both
succeeds and takes the leftover with it. Both halves of the staging fix therefore have real bytes
behind them. Everything else is 37 tests and 37 mutations, every mutation killed by the test that
names it.

What has not happened is a **press**. The stop-install-restart sequence is reachable only through an
`AppHandle`, so nothing has exercised it. The by-hand check is: on this machine, whose sidecar
reports `unknown`, with `tiny` resumed, press **Update the server binary** and confirm the directory
gains `bench.exe`, the row turns `current`, `whisper.incoming` is gone, and dictation still works.

---

## 2026-09-01 (KNEG-84) — the documentation was wrong, and only a probe could say so

The sixth meeting client, and the only one whose wire format was **measured**
rather than read. Worth recording is not the client — it is four hundred lines in
the shape of the five beside it — but what measuring bought that reading could not.

### One documented fact was false, and it was the load-bearing one

`sherpa-onnx-online-websocket-client --help` says *"16-bit samples"*. The wire
carries **`f32` little-endian**. As `f32` the values are speech inside ±1; as
`i16` they are noise.

A client written from that sentence would connect, complete a handshake, send
every frame successfully and transcribe nothing — with no error anywhere, because
this server does not report one. It would have looked like a model problem, or a
microphone problem, or a "streaming does not work on this machine" problem. The
cost of *not* probing was not a day of work; it was a defect with no symptom
pointing at its cause.

The probe was cheap for the same reason it was decisive: the reference client
and the real server were both already on disk, so the measurement was two
processes talking to each other with our code listening in between.

### The control came first, and it is why the rest is evidence

Reference client against real server, reproducing the model's own
`test_wavs/trans.txt`. Then our client against the real server, producing the
same transcript. Only then was the fault run meaningful. Without the first step,
"our client got nothing back" and "this model gets nothing back" are the same
observation.

### The finding that shaped the design was a negative one

`--fault` sent an unparseable TEXT frame and a three-byte BINARY frame before
the audio. **The server answered neither, and the transcript came back
byte-identical to the clean run** — the odd-length frame did not even knock the
sample stream out of alignment.

So this provider has no error channel. That is the exact inverse of the four
cloud clients: `fault.rs` exists because those four read a provider-reported
error and carried on, and here there is nothing to read. The consequences are
concrete rather than philosophical:

- `Incoming` has **no `Failed` variant**. Adding one nothing can produce would
  suggest a channel exists.
- `SessionFault` for this client can only ever be `Transport` or `Unreadable`.
- There is a test named `no_error_frame_is_reachable_from_this_client` whose job
  is to be **deleted deliberately** if sherpa ever grows an error frame — rather
  than a `Failed` arm quietly never firing, which is how a dead branch outlives
  the fact that created it.

A negative measurement is easy to leave unrecorded because it produces no
output. This one decided more of the design than any positive one.

### `text` is cumulative, and appending would have been silently plausible

Every update repeats the whole segment so far. A client that appended would
produce *"After After early After early nightfall"* — wrong in a way that reads as
a model artefact rather than a client bug, especially to somebody who has heard
a streaming recogniser revise itself. `Segments` is that rule and nothing else,
and it is tested against the recorded thirteen-update sequence rather than
against a live model.

The socket half therefore **mutates** its event vector rather than only appending
to it, which no other client here does. Each reader holds the index of its own
current segment; indices stay valid because nothing is ever removed.

### Two mutations in my own harness were no-ops, and the harness said so

Recorded because the lesson keeps recurring. I wrote ten mutations against the
rules; eight were caught and two "passed", which looked like two weak tests. Both
were actually **non-mutations**:

- `split_off(taken)` — `split_off(taken.min(len))`. `taken` can never exceed
  `len`, so `.min` changed nothing.
- `chunks_exact(2)` — `chunks(2)`. The `try_from` inside the `filter_map`
  already rejects a one-byte chunk, so the odd trailing byte is dropped either
  way. Two independent guards, and no single-line edit defeats both.

The second is the more interesting: the test was fine and the *code* was
belt-and-braces. Replacing the whole expression with one that pads did fail it.
Both are now noted in `samples`' own doc comment, because "this test survived a
mutation" is worth nothing until you know whether the mutation was real.

### Deliberately not done

**No reconnect.** No session limit, no token rotation, no billing clock — the
server is a child process. `capabilities.reconnect` is `false` rather than a
recovery path that does not exist.

**`language_detection: false`.** The one capability that differs from `local` in
a way a user feels. A sherpa online model is built for one language and there is
no per-request detection the way `whisper-server` has; declaring it true would
make `validate` accept a session with no language and quietly transcribe English
whatever was spoken.

**The server is not started at launch, and not by the settings click either.**
630 MB of model for a user who never records a meeting, or for one who is only
choosing a model, is a cost neither action advertises. `MeetingRuntime::provider`
starts it when a meeting begins and returns the same port if it is already up.

**`sherpa-stream`'s targets are `not-published`.** The binary ships inside the
offline CLI's archive and is already extracted beside it, so there is nothing to
download. Marking the targets published would have described an install path
this code does not use and cost 24 MB a second time. What the entry supplies is
the two things a path cannot: a port range, and the command fragment that lets
the reaper prove a leftover server is ours — `sherpa`'s own fragment
(`sherpa-onnx-offline`) does not match `sherpa-onnx-online-websocket-server`, so
without an entry an orphaned server would hold its port until the machine
restarted.

**`not_offered` was deleted rather than reworded.** It returned a sentence
saying streaming models could not be used because no client existed. That
stopped being true, and a check that can no longer fire is a check that stops
being read.

### Driven the same day, and the distinction held all the way to the end

A real meeting was recorded through it and the words arrived as spoken. So the
feature works — and the thing worth recording is that **every claim between
"the wire is measured" and "a person used it" turned out to be a separate claim,
and one of them was false.**

The wire was measured. The rules were tested and mutated. The integration test
drove the shipped client against the real server. All green, and the first
person to try it still could not start a meeting: the language caveat pointed at
the field *below* it while rendering underneath that field, `corti-realtime` had
carried the same flag for days without anyone reaching a screen where the
sentence rendered, and the wrong one of the two Nemotron models sorts first and
refuses to install. **None of those is reachable from any test in this
repository.**

The same shape as KNEG-94 earlier the same day, and not a coincidence: both were
finished the moment the measurement existed, and finishing the measurement is
not finishing the feature.

**Still not covered by that run:** *Stop and transcribe*, and the saved note.
The live transcript and the saved one come from different passes, so words on
screen say nothing about the note. And the fault path — the client raises the
error, but nobody has watched it reach `MeetingOutcome::Failed` rather than
being flattened into an empty transcript somewhere above.

---

## 2026-09-01 (KNEG-94) — a defect went looking for a capability, not the other way round

Teams calls are now detected, by the microphone the client holds rather than by a process name.
The code is small. What is worth recording is the sequence of judgement calls, because four of them
were about **what a measurement is worth** rather than about what to build.

### The prediction the plan made was backwards, and that is the interesting part

`COMPLETION_PLAN.md` chunk H said the mic listener had no consumer and that a capability with no
consumer is scaffolding this workspace does not build ahead of time. That reasoning was sound and
the conclusion was wrong, in a way worth naming: it assumed capabilities wait for features. What
actually happened is that a **defect nobody could fix any other way went looking for a capability**.
Teams had been unofferable for three weeks; three separate measurements said no process name would
ever fix it. That is a much stronger pull than a feature request, and the chunk had no way to
express it.

Kept in the doc rather than quietly corrected, because "no consumer yet" and "no consumer, and none
will come" read identically in a backlog and only one of them is safe to act on.

### The control was made cross-process on purpose, and the easy version proves less

`mic_users_probe` could have opened the microphone itself and checked it appeared. That was the
first design. It was replaced with a second process launched via `--hold`, because an audio session
belongs to a **process** and the question the issue asks is whether this code can see a session
belonging to *somebody else*. That those are the same mechanism is true, and it is an argument —
and an argument is exactly what a measurement is supposed to replace.

### The first real run passed its control and was still unreadable

This is the one worth remembering. The probe printed `nothing is capturing` and `PASS` on the
control. Both true. Both useless: **nothing in the output said whether Teams had been open at the
time.** "Teams is running and not capturing" and "Teams is not installed" print the same words and
mean opposite things, and only one of them is the run the issue needed.

The same failure shape as KNEG-88's empty file, one level up. There, a negative assertion passed
against nothing and only a positive control noticed. Here the control existed and was passing —
the missing positive was one layer above it, about the *subject* of the measurement rather than the
apparatus. A control proves the instrument works. It does not prove the sample was in the machine.

Fixed by having the probe print what `meeting_detect::detect` itself sees running, reusing the real
detector rather than matching a name by hand: a second opinion computed beside the first is a second
implementation that can be right when the first is wrong.

### The microphone may strengthen a match and never create one

The rule that keeps this honest. A process holding a capture device that is not a known client and
not on the user's own list is **not reported at all**, no matter how loudly it is capturing. The
alternative — report anything holding the microphone — would mean this application's own
dictation offers to record itself, and would make "something is recording you" a claim a process
detector has no business making about a browser tab.

Tested, and the test was mutated: a version that lets the capture list invent a detection fails four
tests.

### Two signals, and refusing to flatten them into one boolean

`CptHost.exe` cannot exist unless a Zoom call is running. A held microphone is also Teams running
its own audio test, and a call the user placed that nobody joined. Both are `in_call`, and they are
not the same claim.

So `in_call` became a derived value and `CallSignal` carries which one fired, all the way to the
offer window, which now says *"Microsoft Teams is using your microphone — that is usually a call,
but a test call looks the same"* rather than asserting a meeting. The offer is the one place a wrong
detection costs the user something: a window over their work about a meeting they are not in. A user
told the wrong thing can only work out which signal was wrong if the window says which one fired.

### Sealing a field rather than trusting a convention

`in_call` and `signal` are two serialised fields carrying one fact, which is how they come to
disagree. Rather than a comment asking future callers to use the constructor, `in_call` is a
**private field** with an accessor and `Detected::new` is the only way to set it — serde and
`ts_rs` both still export it, so the screen is unaffected. The desktop crate's test helper stopped
compiling immediately, which is the proof it works.

The same argument `MeetingRuntime::live` already makes for deriving "stopping has not begun" from
the lock instead of keeping a second flag beside it.

### One process table, two readings

`survey()` takes the process list and the capture list from a single `sysinfo` refresh. Two
refreshes are two instants: a process that starts in between appears in one list and not the other,
and the resulting `Detected` names evidence that had already gone. Cheaper too, and the poll runs
every five seconds for as long as the application is open.

### What was deliberately not built

The **calendar cross-check** KNEG-94 named as a possibly cheaper alternative. It is complementary
rather than competing — it catches scheduled meetings and misses ad-hoc ones, which is the exact
inverse of what landed — and doing both in one pass would mean neither was measured on its own.

The **UIAutomation text monitor**, KNEG-63's other half, is now closed as declined rather than
deferred. No consumer, and unlike the microphone half no defect pointing at it either; a continuous
read of the focused element is a materially larger privacy surface than anything else here and there
is nothing on the other side of the scale. A decision should read as a decision, not as unfinished
work.

### Still not done, and it is not the same claim

**Nobody has watched the offer window appear during a real Teams call.** The signal is measured and
the wiring is tested. Those are two different claims and the second does not imply the first —
recorded in `BENCH_CHECK.md` item 6 rather than left implied by a closed issue.

---

## 2026-08-31 (KNEG-115) — measuring the cost without choosing the fix

KNEG-115 says its own fix *"belongs to the repo owner rather than being chosen in passing"*, because
it changes when the **default** hotkey fires. It also says what would inform that decision and had
not been done: *"whether that is noticed depends on how quickly the overlay appears and whether the
second press stops it — not measured, and worth measuring before deciding severity."*

That half needs nobody's hands. Five tests now drive the shipped `ChordWatcher` with the exact
key-down and key-up order a person produces:

```
Ctrl+Win+Left, once                       1 fire
Ctrl+Win+Left, twice                      2 fires
Ctrl+Win held, arrow tapped four times    1 fire
Ctrl held, Win tapped twice               2 fires
LeftControl+LeftSuper (a sided chord)     1 fire
```

### Two fires is the finding, not one

`dictation::on_hotkey` calls `DictationRuntime::toggle`. So an even number of fires is not a pair
that cancels out: **the first starts recording and the second stops it, transcribes what the
microphone heard in between, and puts the text at the cursor through a synthetic paste.**

A user on the default binding who switches virtual desktop, works for a while, and switches back has
recorded that interval and had a transcript of it typed into whatever had focus. The issue said "a
dictation starts on the way past". It is worse than that, and the difference is the difference
between an annoyance and something that types your speech into a document.

The toggle-and-paste half is read from `on_hotkey` and the inserter, not executed — the fire counts
are measured, the consequence of a fire is traced. Both are labelled that way where they are
written.

### What bounds it, in both directions

Holding Ctrl and Win while cycling four desktops is **one** toggle, not four: rule 2 refuses while a
non-modifier is held, and the arrow going back down brings one with it. But releasing and
re-pressing either modifier re-arms, so Control held with the Windows key tapped twice **is** two
toggles.

And a sided chord is no escape from this one. It is from AltGr, which is why KNEG-37 and this are
separate issues — `LeftControl+LeftSuper` is a prefix of `Ctrl+Win+Left` exactly as the unsided
chord is.

### The fix is still not chosen, and the exposure is now disclosed

All three options in the issue cost something real, and the one it calls honest — fire on release
— adds the hold time to every dictation start, which is the latency `ModifierOnly` exists to
avoid. That is a trade for the person who lives with the default, and choosing it in passing would
be deciding the behaviour of the shipped default on the way past — which is, with some irony,
exactly the failure being warned about.

So `hotkey::prefix_cautions` warns and changes nothing, which is the pattern KNEG-37 established for
AltGr and needs no decision at all. On screen:

> Control+Super fires as soon as both keys are down, so it also goes off on the way into any longer
> shortcut that starts with them. On this platform that includes Ctrl+Win+Left, which switches
> virtual desktop. Dictation is a toggle, so two of those record everything in between and put the
> transcript wherever the cursor is.

Which chord collides with which keystroke is asked of the **real matcher**, exactly as
`altgr_collision` is, for the same reason: a predicate reasoning about modifier names would be free
to drift from the behaviour in precisely the cases nobody wrote a test for.

**Every modifier-only chord gets a caution, not only the five with a named example.**
`COMMON_PREFIXES` cannot be exhaustive — every two-modifier chord is a prefix of something — and a
warning that appeared only for the listed keystrokes would read as a clean bill of health for the
sixth. `Alt+Super` gets the general sentence and no invented example.

**Only the handled action is told what it costs.** Four of the five actions have no handler;
telling one of those that it records and pastes would invent a consequence it does not have.

### Two cautions, kept apart

`Control+Alt` on a Nordic layout now produces two sentences, and a test that asserted *exactly one*
had to be re-scoped rather than relaxed. They are different facts: AltGr depends on the layout,
being a prefix depends only on the chord having two keys, and either holds without the other. On a
US layout the AltGr one disappears and the prefix one stays — a US keyboard cannot press AltGr and
can certainly press Ctrl+Alt+Delete.

That also closes a loop worth noticing. KNEG-37's caution now suggests a sided chord as its remedy,
and KNEG-35 made sided chords typable. Someone who follows that advice gets a chord that is still a
prefix, and `the_altgr_remedy_is_not_a_remedy_for_this` is the test that says so out loud rather
than leaving them to find out.

---

## 2026-08-31 (KNEG-117) — the brute force was the weaker half, and the arithmetic says so

KNEG-88 found one intermittent test in `kw-storage`, and its real content was that a credential
check had been passing against an empty file. The obvious follow-up was to run the same hunt over
the whole workspace.

**Run: 40 rounds, 33 binaries, 1,320 runs, every thread count, control passed, nothing found.**

### What that is worth, stated rather than rounded up

Not much, and the arithmetic is why. The `kw-storage` flake fired **twice in four hundred runs of
that binary** — about 0.5% per run. Forty rounds is forty runs of each binary, so the chance of
catching something at that rate is about **18%**. A clean result at this depth is closer to "not
looked at properly" than to "clean", and matching KNEG-88's confidence across the workspace would
be roughly four hundred rounds.

Worth writing down because the temptation is to read 1,320 runs as a big number. It is a big number
of runs and a small number of *rounds*, and rounds are the unit that matters here.

> **Superseded 2026-09-01.** The four hundred rounds were run. This paragraph said they would cost
> "several hours of a machine doing nothing else"; timed, a round is 22 seconds and the whole run
> is about two and a half. That estimate is the only reason the depth was deferred twice, and it
> was wrong by a factor of four. See the 2026-09-01 (KNEG-117) entry.

### So the second half was a search rather than a loop

The defect KNEG-88 found has a shape: **an assertion that something is absent, checked against a
resource that may not have been fully written.** That is greppable, and unlike the loop it does not
depend on catching a rare event.

Seventeen candidate sites across the workspace; ten had a positive claim beside the negative and
were fine. Of the remaining seven, five were false positives of the search (a multi-line
`assert_eq!` the pattern did not see, or a test whose whole subject is that nothing happened). Two
were real and both are now hardened:

**`sherpa::the_staged_wav_is_cleaned_up_even_when_the_process_cannot_start`.** It asserted no file
matching `sherpa-input-` remained. That is trivially true of a run that never staged one — so a
`transcribe` failing before the write, or a rename of the prefix, would have left it green while
proving nothing. It was not vacuous today, which is exactly the problem: nothing would have said so
when it became vacuous. It is a claim about raw audio not being left on disk, which is worth more
than most. The control is the scratch directory, which now does not exist beforehand, so
`transcribe` creating it proves the function reached `create_dir_all` — and the WAV write is the
next statement. Mutating `transcribe` to fail before staging turns it red.

**`discovery::no_temporary_file_is_left_behind`.** "Nothing else is in the directory" is also true
of an empty directory. One line asserting the discovery file is there turns it from a tautology into
an observation.

### The lesson, in a form that survives

A negative assertion is only as good as the positive one beside it. Neither of these was broken;
both were one silent change away from being meaningless, and nothing in the tree would have said so.
The search that finds them takes minutes. The loop that finds them takes hours and mostly does not.

`tools/flake-hunt/hunt.mjs` also learnt something in the process: its first workspace run reported
`generated_ipc_types_match_the_rust_types` failing nine times in thirty, which was a Rust type and
its generated TypeScript being edited while the hunt ran. A false finding that names a real test is
worse than an ordinary one, so a run whose binaries changed underneath it is now reported as **void**
rather than as a result.

---

## 2026-08-31 (KNEG-38) — the ambiguity is real, so it is named rather than resolved

WASAPI loopback from an output device with nothing playing delivers **no callback at all**, not a
stream of zeros. So *"nobody else spoke"* and *"the loopback never worked"* produce byte-for-byte
the same nothing, and both arrived on screen as `MeetingOutcome::NothingTranscribed` — along with a
third case that is neither of them.

### What could be separated, and what could not

Nothing this side can separate the first two. Any code claiming to would be inventing evidence, and
the label already said so honestly: *"no speech was recognised, or the provider returned nothing"*.

The third case was hiding in there and **can** be separated: audio was captured, it was audible, and
none of it was transcribed. That is not a quiet meeting. It was being reported as one.

So `Delivered` is a four-way answer per capture — `NotCaptured`, `Nothing`, `Silence`, `Audio` —
folded in the recorder's drain loop as the blocks go past. The outcome carries one for the
microphone and one for the system audio, and the sentence branches on them:

* **either side heard something** — *"and none of it produced a transcript — so this is a
  transcription problem rather than a quiet meeting."* First in the ordering, because it is the only
  branch that should send anybody looking for a cause.
* **everything delivered was digital silence** — nothing was said within reach.
* **nothing was delivered at all** — *"this is what a meeting nobody spoke in looks like, and also
  what a capture that did not work looks like. They cannot be told apart from here."*

The last one is the honest version of the thing this issue asked for. The bench check's wording was
*"zero samples must read as nobody else spoke rather than a failure"*, and reading it that way would
be a guess in the other direction. What the screen now does is say which of the two it is looking at
— having ruled out the third — and explain why they look alike.

### An empty block is not a block of silence, and that is the whole fold

`Delivered::plus` distinguishes an empty slice from a slice of zeros. Collapsing them — the obvious
thing, since both contain no sound — would destroy the distinction before anything downstream could
see it. It is also the first thing the tests check.

The fold is monotone: `Nothing` to `Silence` to `Audio`, never back. A meeting that goes quiet for
its last half hour has still heard something, and the question is whether anything was ever audible
rather than whether the end was.

And it folds the **per-source** blocks, not the mix. The mix is the sum, where a silent system feed
under a live microphone is invisible, and telling those apart is the point.

### `NotCaptured` is not `Nothing`

A meeting recorded without system audio has a reason on `Sources` and no defect behind it. Starting
that tally at `NotCaptured` rather than `Nothing` is what stops the screen reporting a capture that
was never asked for as one that fell silent.

### Still on the by-hand list

With the speakers muted, confirm the sentence a real meeting produces. Everything above is measured
in unit tests against synthetic blocks; no meeting has been recorded since it landed.

---

## 2026-08-31 (KNEG-116) — asking the thread instead of inferring from its silence, and a state name that stops lying

`pump` returns `Ok` when its audio channel closes. At Stop that is exactly right. Reaching it while
a session is still held means the recording thread went without being asked — `record` returns on
`Finish`, on `Cancel` and on its command channel disconnecting, and all three run only after the
session has been taken. So that arm meant a panicked recorder, and the state reported was
`RecordingWithoutTranscript`, whose first word was the one thing that had definitely stopped.

KNEG-95 chose to report it anyway, on the grounds that it was strictly less wrong than the plain
`Recording` it replaced, and filed the rest.

### The fix is to stop inferring

A closed channel and a dead thread look identical from outside, and they are not the same fact. So
the thread says which, itself: a `Drop` guard reading `std::thread::panicking()`, writing
`RecorderEnd::OnPurpose` or `RecorderEnd::Panicked` into a `OnceLock` the runtime already holds.

A guard rather than a line at each return, because `record` has five exits and **a panic is not one
of them** — anything written at the returns would miss the only case worth naming.

**The drop order is load-bearing.** The guard is the first binding in `record` and `audio` is a
parameter; bindings drop in reverse order of declaration, so the guard runs before the sender does.
The cell is therefore written before the pump can observe its channel closing. That is the same
ordering trick `Live::transcript_failure` already depends on, and it is why reading the two together
is meaningful rather than a race.

### A fifth state, now that there is something to distinguish

`MeetingState::Stalled`: nothing is being recorded and nothing asked for that. `is_running()` stays
true, deliberately — whatever was captured before the thread went is on disk, and a state that hid
Stop would throw the recording away in order to report that the recording stopped.

Named for what is true, which is the rule KNEG-95 set for its own state and the rule this one was
filed for breaking.

### The compiler could not catch what adding it broke

`tsc --noEmit` passed with `stalled` added to the union and both screens still asking
`state === "recording" || state === "recording-without-transcript"`. **Adding a member to a string
union does not break a `===` comparison.** So the notification window and `Settings > Meetings`
compiled cleanly and would both have answered *not recording* — offering "Start recording" for a
session that was still held, with a WAV still growing on disk. That is the precise defect KNEG-95
exists to fix, reintroduced by a state added to fix a neighbour of it.

`labels.meetingIsLive` is an exhaustive `switch` with a `never` in the default arm. A sixth state
now fails to compile there, rather than quietly losing a button somewhere else. `meetingStateLabel`
sits beside it for the same reason.

That is worth separating from the rest: the type system was consulted, said yes, and was wrong to.
It was not asked the question it can answer until the switch existed to ask it.

### Verified

`the_recorder_guard_can_tell_a_panic_from_a_return` runs a real thread into a real panic rather than
reasoning about `std::thread::panicking()`, which is easy to write backwards and impossible to see
is backwards. The rest is pure: three distinct sentences, asserted distinct from each other, because
a formatter that collapsed two of them would pass every individual assertion.

### Still not observed

No recorder thread has ever been seen to panic in this project. The case is reached by reading
`record`'s exits. What changed is that it is now reached by the thread saying so, and that the
screen says the true thing when it does.

---

## 2026-08-31 (KNEG-96) — between "died during startup" and "we killed it" there was no observer at all

The local whisper server went away twice in one afternoon on 2026-08-28, unused, and the record
could not say whether it had crashed, been killed, or exited cleanly. `start` reports a child that
dies *during* startup, and `stop` ends one deliberately. Between those two, nothing was watching:
the only trace of a death was a later connection refused with no explanation attached to it.

This does not reproduce the exit. It makes the next one explain itself: a watcher task polls the
child every five seconds and, when it finds it gone without `stop` having been called, logs the
exit status, how long it had been running, and the tail of its diagnostics — then clears the PID
record.

### It deliberately does not restart anything

The transcription and import paths already health-check the recorded port and revive the remembered
model themselves (`2fe5825`). A second thing that restarted servers would race them. What was
missing was never recovery; it was an explanation, and conflating the two would have produced a
supervisor nobody asked for.

### stdout is still thrown away, and that is the reason the tail is safe to log

`start` sends stdout to `Stdio::null()` precisely because it can carry recognised text. stderr
carries the loader and model diagnostics — which is exactly what a post-mortem needs, and is
already shown to the user by `ProcessError::ExitedDuringStartup`. The distinction was already made
in the code; this relies on it rather than re-deciding it.

### Two ways to get this wrong, both closed

The child handle moved behind an `Arc<tokio::sync::Mutex<..>>`, because `stop` needs it too and a
watcher parked in `wait()` would hold it for the life of the process. Polling instead, at five
seconds: this is a post-mortem, not a supervisor, and nothing acts on the answer.

And `stop` sets a flag **before** it kills. Without it, every deliberate model switch would log an
unexplained death — which is precisely the noise that makes a real one easy to scroll past. The flag
is read again on the far side of `try_wait`, because `stop` can set it while the lock is held.

### What a test can see

A log line is not assertable, so the tests watch the PID record instead: same code path, same
trigger, and a record naming a dead process is independently the thing that makes a reused process
id look like a live server. Three mutations — removing the watcher, making it notice and say
nothing, and dropping the flag from `stop` — each caught by the test written for it.

### Still open underneath it

**Why the server exits.** That needs the next occurrence, and until one happens the two candidates
this issue names are still both live. What has changed is that the next occurrence will say which.

---

## 2026-08-31 (KNEG-88) — the flake was the control, and the control was the only honest thing in the test

One line in the carry-forward: *"a `kw-storage` test failed once and passed on re-run"*. The report
did not say **which** test, which is half of why answering it needed a session rather than a minute.

`tools/flake-hunt/hunt.mjs`, written for this and committed: build the test binaries, ask **cargo**
which they are, run a control, then run them repeatedly with the thread count cycling through 1, 2,
4, 8 and 16. Four hundred rounds. It named the test:

```
kw_storage-... :: import::tests::no_plaintext_token_appears_anywhere_in_the_target_file
  failed 2 time(s), at --test-threads=8
```

Two in four hundred, and only ever under eight threads — which is to say, only ever on a machine
busy enough to matter.

### Which assertion, and why that is the whole finding

Eighty more runs to catch the message. It was not either of the two security assertions. It was the
**positive control**:

```
panicked at crates/storage/src/import.rs:1035: the slot reference should be there
```

The test greps the bytes of `kw.db` for a refresh token and an access token and asserts neither is
there, then asserts a slot reference *is*. When the control fired, the main database file contained
**nothing** — the import had committed, `Db::close` had returned, and the rows were still in the
write-ahead log. So both "no plaintext token here" assertions had just passed against an empty file.

That is a false green in the exact place a false green is worst: a test whose whole purpose is to
prove a credential did not reach disk. And the only reason it was visible at all is that somebody
wrote the third assertion. **The flake was the control doing its job.**

### The fix is also the stronger claim

SQLite in WAL mode is three files, and a committed row can be in any of them. Greping only `kw.db`
was never what the test's name says: a refresh token sitting in `kw.db-wal` is exactly as leaked as
one in `kw.db`, and the old test would not have seen it. `every_database_file` reads the main file,
the `-wal` and the `-shm`. The negatives get stronger and the control becomes deterministic in one
change, because the row is now found wherever it actually is.

### Not left resting on a 0.5% event

A regression test that reproduces two runs in four hundred is not a regression test. Holding the
database open forces the same state every time — nothing has closed, so nothing has checkpointed —
and `a_row_that_is_only_in_the_wal_is_still_found` asserts the helper finds a row the main file does
not have. Its first assertion is the *premise*: if SQLite ever checkpoints eagerly enough to put the
row in the main file, the test says so rather than passing. Reverting the helper to the main file
alone fails it every time.

### `Db::close` was overstating itself

Its comment read *"Called on shutdown so the WAL is checkpointed rather than left for the next
launch to recover."* Measured: not always. SQLite checkpoints when the last connection closes and
skips it if it cannot take the lock. Nothing in the application depends on it, because the WAL is
recovered on the next open — but a test did, silently, and the comment now says which.

### What the hunter's own control caught

Its first version reported **100% failures with no output** under every thread count, including what
should have been the control. Each binary path carried a trailing carriage return — the producer
translated newlines, the consumer stripped only the line feed — so nothing was executed at all. A
harness that fails everything is measuring itself; the same mistake in the other direction would
have printed a clean result and been believed. The committed tool runs a control first and **refuses
to report clean unless it passed**.

And the detector has a control of its own: a deliberately unreliable test was planted in
`crates/storage/src/settings.rs`, the hunter run against it, and it named the test and the thread
counts it failed under — then removed. A flake hunter that has never caught a flake is a script
that prints "clean".

### The reporting gap, which was the fixable half of the original report

The tool parses libtest's own `test <name> ... FAILED` lines and reports the name, the count and the
thread counts. A non-zero exit with no named test — a crash, a binary that would not start — is
reported as exactly that rather than counted as clean.

---

## 2026-08-31 (KNEG-106) — the backpressure is the bound, and the first test for it was measuring the scheduler

`extract_tar_xz` filled a `Vec<u8>` with the entire decompressed tar before looking at one entry,
because `lzma_rs::xz_decompress` writes into a `Write` and offers no streaming `Read`. The
`max_bytes` ceiling counts bytes reaching `dest`, and the `Vec` was full before the first one got
there, so a `.tar.xz` was a memory bomb no ceiling could touch.

The fix is the option the issue called honest: run the decompressor on its own thread writing into
a `sync_channel`, and read from the other end. A full channel blocks the producer, so the bytes in
flight cannot exceed the channel's depth however large the archive decompresses to. **The
backpressure is the bound** — there is no separate check that could fall out of step with it.

### Two things it does not bound, both said out loud

`lzma-rs` allocates an LZMA2 dictionary whose size the xz header declares, inside the decompressor
and outside the channel. A few megabytes for any real archive, and not attacker-chosen here anyway,
since `extract` runs only after a mandatory SHA-256 matched. "Streaming" reads as "constant memory"
and it is constant *plus a header-declared dictionary*, so the comment says which.

And a decompression failure arriving after the consumer stops is not reported: dropping the reader
closes the channel and ends the producer. `extract_tar_gz` and `extract_tar_bz2` already have
exactly that property — their decoders are driven by the tar reader and stop when it does — so
this matches the module rather than adding a hole. A consumer that reads to the end always sees the
error, because it travels in-band as the last item rather than through a side channel.

### The first test was measuring the scheduler

It ran a producer and a consumer concurrently, counted how far the producer got ahead, and asserted
the gap stayed under the bound. It passed. Then the mutation harness widened the channel to a
hundred thousand blocks — **sixty-four gigabytes of queue** — and it passed again, because a
consumer that keeps up keeps the observed gap small whatever the queue can hold.

Two of three mutations sailed through. The replacement lets **nothing** read at all and asserts the
producer cannot finish a stream twice the bound, with a one-second timeout in the safe direction:
expiring is the pass, and only the producer *finishing* fails it, so a slow machine cannot cause a
red. An unbounded channel finishes it in milliseconds.

The second miss was subtler. Replacing `buf.chunks(BLOCK)` with `buf.chunks(usize::MAX)` — which
moves the unbounded buffer out of the `Vec` and into `BlockWriter`, where it is just as unbounded
and much harder to see — changed nothing observable, because a producer fed exactly one block at a
time behaves identically either way. It needed its own test writing a single oversized slice, not a
second assertion in the first one. Three mutations, three tests, each caught by the one written for
it.

The lesson is the one this repository keeps relearning in a new costume: a test that passes is not
evidence until something has made it fail.

---

## 2026-08-31 (KNEG-35) — one table, two readers, and a sentence with a hole in it

`keys.rs` has expressed `RightControl+Super` since the hook was written — the headline capability
of running a low-level hook at all, since no cross-platform shortcut API can see which side a
modifier is on. No accelerator a user could type reached it. `hotkey::MODIFIERS` had nine unsided
spellings, so `classify` read `RightControl` as *the key*:

```
     RightControl+Super -> Standard { accelerator: "RightControl+Super" }
RightControl+RightShift -> Invalid { reason: "it names 2 non-modifier keys; a shortcut may have one" }
```

The first went to the system register, the one mechanism that cannot tell the sides apart. The
second was refused with a message blaming the user's spelling for our own missing alias.

### One table, because two lists put both failures one edit away

The fix is not "add the sided spellings to `MODIFIERS`". Two lists of the same set drift, and they
drift in two directions with different symptoms: a spelling `classify` accepts and `Chord::parse`
does not becomes a shortcut the screen calls hookable and `KeyHook::install` then refuses; a
spelling `Chord::parse` accepts and `classify` does not is this issue.

So `keys::SIDED_MODIFIERS` is the one table, `Chord::parse` reads it, and `classify` reads it
through `keys::sided_modifier`. The unsided list stays separate and stays in `hotkey.rs`, because it
answers to something different — the shortcut plugin. That is why `Win` is absent from it and
present in the chord parser: the plugin rejects `Win`, and being stricter than the platform is a
different mistake from being looser.

`every_sided_spelling_the_chord_parser_takes_is_a_modifier_here` is what makes the shared table more
than decoration. A constant only one side actually consults looks identical from the outside.

### The third state nobody had a name for

Adding sided spellings as modifiers creates a case that did not exist before: `RightControl+D`. It
would have fallen through to `Standard` and been handed to the register, which cannot see the side —
strictly worse than the old behaviour, because the old behaviour at least refused.

Neither mechanism can take it. The register is the only thing that handles an ordinary key and
cannot see sides; the hook is the only thing that can see sides and `Chord::parse` refuses anything
that is not a modifier. So it is `Invalid`, with **both** ways out named — drop the key, or drop the
side — and a test asserting the classifier accepts each of them. A refusal that suggests something
the same field then rejects is the defect this issue mostly was.

The same reasoning removed a piece of advice: `explain()` told a user without the hook to *"add a
regular key, for example {accelerator}+Space"*. For a sided chord that produces an `Invalid`. It now
says there is no accelerator to fall back to, because there is not one.

### The caution can finally name a remedy, and it is checked rather than asserted

KNEG-37's AltGr warning deliberately named no remedy: a sided chord avoids AltGr completely, and
the settings field rejected every sided spelling. It accepts them now.

`keys::sided_escape` builds the suggestion from the chord that actually collided and then **passes
it back through `altgr_collision`** — the same matcher that produced the warning. AltGr being left
Control and right Alt specifically is a claim about when a chord fires, and this module's standing
rule is that such claims are answered by running the watcher rather than by reasoning about names.
If the candidate still collides, no remedy is named. Mutating `RightControl` to `LeftControl` in the
builder — the AltGr side — makes the re-check reject it and the test fail, which is what says the
re-check is load-bearing rather than ceremony.

### The hole in the sentence

Both AltGr cautions had shipped like this:

```
This layout types '@'                      with Control and Alt together, and Windows sends
```

Line continuations in the Rust string literals had lost their backslashes in an earlier edit, so the
source indentation became twenty spaces in the middle of a sentence on screen. `cargo fmt` does not
look inside a string literal, and the tests asserted `reason.contains("AltGr")`, so nothing caught
it — it was found by printing the text and reading it, which is the only thing that ever finds
this class.

`no_caution_has_a_hole_where_a_line_continuation_should_be` asserts no caution reason contains a run
of two spaces. Cheap, and it fails the moment a continuation is lost again.

### Not closed by this

A person typing a sided chord into `Dictation > Shortcuts` and watching it fire. The hook path is
measured — `keyhook_probe` injects `RightControl+RightShift` and sees two fires for two presses —
and the classifier is now measured, but the two have never been driven end to end from the screen.
That is KNEG-47's territory.

---

## 2026-08-31 (KNEG-114) — the control the gate asked for, and the hole the gate turned out to have

`meetings.detect` holds the allow and deny lists deciding which running applications count as a
meeting. Every link existed except the last one: the key is read by `Detector`, a command writes it,
a getter reads it, both are registered, both have IPC wrappers, both have dev fixtures — and no
screen called either. The lists were settable only by editing SQLite by hand. The fourth instance
of that pattern, and the first found by `tools/settings-audit/scan.mjs` rather than by a person
reading a screen.

The control is two textareas in the Detection section of `Settings > Meetings`, under the list of
running applications — deliberately, because the name to type is the one each detection there
reports. `parseKeyterms` became `onePerLine` and now serves all three fields, since keyterms and
both lists are the same thing on screen and are normalised the same way in Rust.

### The mutation the fix was supposed to fail, and did not

The habit is to break the fix and watch the gate go red. Replacing the call and leaving the import
in place kept it **green**.

The check was `new RegExp(`\\b${wrapper}\\b`).test(component)` against the whole file, so an
import satisfied it. Every one of the nineteen reachable keys had been passing on a test that a
screen could satisfy by importing a function and never calling it. Nothing was wrong in the tree —
the finding is that the tree being clean had stopped being evidence, which is the exact failure
`scan.test.mjs`'s own header warns about two paragraphs before this code.

### The obvious tightening was wrong, and the tree is what said so

Requiring an open parenthesis after the name separates `setMeetingDetectLists({` from
`setMeetingDetectLists,` in an import list. It also reported `localApi.enabled` as having no way in,
because `IntegrationsApi.tsx` writes:

```tsx
void guard(api.running ? stopLocalApi : startLocalApi);
```

which is a real call by reference with no parenthesis anywhere near the name. **A gate that invents
an unreachable setting is worse than one that misses a reachable one** — the first sends someone
to build a control that already exists, and erodes trust in every other line the gate prints.

So the import statements are stripped and the mention is then taken at face value. It cannot tell a
name in a comment from a name in use; that is written down at the function rather than left to be
rediscovered.

Two things worth separating: I predicted in the first draft of that doc comment that *"no declared
surface passes a wrapper by reference"*, and the very next run refuted it. The prediction was cheap
and running it was cheap; writing the prediction down is what made the refutation visible instead of
silently shipping a false accusation.

### One test was passing for a reason that had just expired

`an unreachable key must say why` deleted the note from `meetings.detect` — the only key
declared unreachable. Making it reachable would have left that test green forever without exercising
anything. It now sets `reachable: false` on a key itself rather than borrowing whichever one the
backlog happens to hold, so it survives the backlog emptying.

### Not closed by this

Whether the command *works* when called. It has still never been driven — not by a screen, not by
hand. The round trip through `kw_storage::settings` is the same one every other meeting setting
uses, and `kw_platform::meeting_detect::detect` has tests for allowing, blocking, duplicate spellings
and blank entries; what has not happened is a person typing a name into the box and watching the
offer appear. That is part of KNEG-51.

---

## 2026-08-31 (KNEG-65) — a rule carried from upstream, measured for the first time, and three quarters wrong

`kw_storage::paths` has relocated the model cache away from the user's own directory since the port,
on a rule written as *"non-ASCII **or space**"* and applied to the binaries' own directory as well
as to the files they read. Nobody had ever run it. `PLATFORM_SUPPORT.md` said so in as many words:
*"the fallback has not been exercised here."*

It cost about twenty minutes to find out, and the answer is much narrower:

```text
                                  a space        a non-ASCII character
the model file                    loads          FAILS
the audio file                    transcribes    FAILS
the binary's own directory        runs           runs
```

**A space breaks nothing, anywhere.** `whisper-server` loads `ggml-tiny.bin` out of `model space/`
and `sherpa-onnx-offline` transcribes a wav from `ljud plain/`. So an ordinary Windows account named
`Ann Marie` was being sent to a machine-wide `%ProgramData%` cache — models shared across every
account on the machine, and a "fell back" notice on her screen — to avoid a failure that does not
happen.

**The binaries' own location breaks nothing either.** This was the load-bearing half of the old
comment: *"`whisper-server` loads its sibling `ggml` libraries relative to its own directory, and
the native code chokes."* It does not choke. It printed
`load_backend: loaded CPU backend from ...\Håkan Test\bin\ggml-cpu-cascadelake.dll` and carried on.
`sherpa-onnx-offline`, `llama-server` and `ffmpeg` all do the same. Four out of four, so `sidecar_dir`
stopped relocating at all — which is not only tidiness: `%ProgramData%` is a directory an
unprivileged account may not be able to write to, so the old fallback could turn a cosmetic problem
into an install failure.

**What is real** is a file the ASR binaries open by path. Both exit 127. `whisper-server` says
nothing at all after `loading model from ...`; `sherpa-onnx-offline` says `Errors in config!` for a
model and `Failed to read '...'` for audio. So the fallback stays for `model_cache_dir` and
`audio_temp_dir`, on evidence rather than on inheritance.

### The decomposition was the whole method

Four confounded variables in one sentence: space against non-ASCII, and the binary's path against
the files it reads. Testing "a path with a space and a non-ASCII character in it", which is how the
claim was written and the obvious thing to try, reproduces the failure and teaches nothing — the
first run did exactly that and looked like a confirmation. Varying one at a time is what turned a
confirmed folk rule into three findings.

### The probe caught itself being wrong

`crates/storage/examples/native_path_probe.rs` is committed so this can be re-run, in the shape
`altgr_probe` already set. Its first version used `whisper-server --model X --help`, on the
assumption that the model is loaded before the usage text is printed. It is not, and the probe
reported `DIES` for every case **including the control** — which is the only reason the mistake was
visible at all. A probe with no control would have printed three plausible failures and been
believed.

The version that ships starts the server and polls the port, because the only honest evidence that a
model loaded is a server that answers.

### What is still not measured, and is now the only part left

**A real Windows account whose own name is non-ASCII.** Everything above used awkward directory
names under an ASCII profile, which exercises the binaries but not the relocation a profile name
triggers. That relocation — models landing in `%ProgramData%`, the screen saying so, a Parakeet
model installed there transcribing — still needs somebody with a `Håkan` account. It stays in
`BENCH_CHECK.md` as the remainder rather than being quietly closed with the rest.

Also unmeasured, and named rather than assumed away: no released build exists (KNEG-43), so nobody
has models in the old location. After a first release, narrowing this rule would move where models
are looked for and would need a migration; today it moves nothing.

---

## 2026-08-31 (KNEG-95) — the lock is the arbiter, and the state leads with the word that is still true

The last of the 2026-08-28 meeting silence. Both OpenAI Realtime sockets closed within milliseconds
of connecting; the application said **Recording**, kept the indicator up, captured both streams for
as long as it was left running, and said nothing. KNEG-79 fixed the end of that meeting — Stop now
reports the provider's own sentence. This is the middle of it.

The shape was the repository owner's to pick, and was picked: **keep recording, and change the
indicator to say the transcript died.** Not stop the recording, and not fall back to the whole-file
pass immediately. The argument is the one artefact that cannot be recreated: the WAV is what saved
the 28 August session, `record` already keeps writing when nothing is consuming the audio — on
purpose, with a comment saying why — and the saved note comes from the whole-file pass over that
file rather than from the live partials. Stopping the recording to report a dead provider would
destroy the valuable half in order to fix the misleading half.

### `MeetingState::RecordingWithoutTranscript`, and why the name matters

The first word is the one that is still true. In the enum, in the JSON on the wire, in a log line
and on the screen, a reader who sees only the first word is not misled: the microphone is open, the
file is growing, and the indicator the brief requires is still up. `TranscriptLost` would have been
shorter and would have invited exactly the wrong inference.

`MeetingState::is_running` came out of `emit_state` at the same time. The tray rule was
`state != MeetingState::Idle` written inline, which is correct and is also the kind of thing a
fourth variant walks past. Now there is one place to answer it and a test that asks all four.

### The lock is the arbiter, and that is the whole design

The hard part was never the state. It was deciding **which ending is worth announcing**, because the
pump ends on every path — including the ordinary one, where Stop closes the recorder and the pump
drains and returns.

The trap: a provider that faults on the *final* frame ends the pump during `finish_recording`, which
runs the whole-file pass and can take minutes on a long meeting. An announcement there would
overwrite `Finishing` with "the transcript died" and leave the user looking at it until the pass
returned. That is not a narrow race; it is a wide and ordinary one.

`live` is now an `Arc<Mutex<Option<Live>>>`, the pump's own task holds a handle to it, and
`announce_transcript_ended` decides and emits **while holding that lock**. `stop` and `cancel` take
the session out under the same lock, so *"there is still a session here"* is exactly *"stopping has
not begun"*. One fact, not a second flag that could drift out of step with it. Emitting after
releasing the lock would reopen the same window, which is why the emit is inside it.

**And a second race underneath it, found by asking what `stop` actually holds.** `stop` takes `Live`
out and then spends the whole-file pass *outside* the lock, and `start` refuses only while a session
is held — so a second meeting can begin while the first is still finishing. A late pump task would
then find *a* session, believe it to be its own, and mark a healthy new meeting as having lost its
transcript. `is_this_session` compares the fault cell with `Arc::ptr_eq` rather than trusting
presence. The cell is the session's identity because it is already per-session and already shared
with exactly the task that needs it; a counter would have been a second thing to keep in step.

### `pump.is_finished()`, narrowed to the one case the cell cannot cover

KNEG-95 named `status()` not consulting `pump.is_finished()` as part of the gap, and it is consulted
now — but the interesting part is what it is *for*. The announcement is written by the pump's own
task **before that task returns**, so the join handle cannot report finished first. "Finished, and
nothing announced" therefore means exactly one thing: the task panicked, or it was aborted. There is
no provider sentence for either, and the screen still must not claim a transcript is being produced.
Without that ordering the check would be redundant; with it, it is precise.

### One sentence, not two

`live_transcript_ended` is the only formatter. The indicator's sentence mid-meeting and the outcome's
sentence at Stop are the same string from the same function, and a test asserts the two call sites
agree rather than trusting that they were written to. A user who reads the indicator and then reads
the outcome is not told two stories about one failure.

Its `Ok` arm is the one worth reading twice. The pump returns `Ok` when the audio channel closes,
which at Stop is what is supposed to happen. Reaching it *while a session is still held* means the
channel closed with no Stop behind it, and `record` has no path that ends by itself — it returns on
`Finish`, on `Cancel`, and on the command channel disconnecting, all three of which run only after
`stop` or `cancel` has taken the session. So that arm means the recording thread panicked, and the
recording has stopped along with the transcription.

**That is the one case where the state is wrong in its first word, and it was reported anyway.** The
alternative was the silence this whole change exists to end, and the sentence — which is what a
person actually reads — said the true thing. Filed as **KNEG-116** (Low) rather than left in a
comment: a fifth state for a case reachable only by a panic, and untestable without one, was more
machinery than the fact justified — and that is a judgement somebody should be able to revisit.

**Revisited the same day, and it was the wrong call.** The fifth state was the smaller half; the
larger one was that the case had to be *inferred* at all. `MeetingState::Stalled` now exists, and
the recorder thread reports how it ended rather than the runtime guessing from a closed channel.
See the KNEG-116 entry.

### Where it shows

The indicator window keeps its red edge, its timer and its Stop button, and changes its second line
to *"live transcript stopped — still recording"* in amber. Amber rather than red for the same
reason `.caveat.warn` splits the mark from the prose: the red edge means **recording**, which is
still true and is the one indicator the brief requires. Painting the line red as well would say the
recording had failed, when the recording is the half that is working.

The provider's own sentence is too long for a 392x92 panel and goes to `Settings > Meetings`, which
has room for it, together with what happens next: recording continues, and Stop will still
transcribe the whole recording. The live-transcript panel there says its lines are the last ones
rather than the most recent ones, because "replaced as it is revised" stops being true the moment
nothing more is coming.

### What this did not do

**No provider was faulted to test it.** The unit tests cover the decisions — which state, whose
session, which sentence — and `announce_transcript_ended` itself is not among them, because it takes
an `AppHandle` and nothing outside a running application can construct one. The by-hand check is in
`BENCH_CHECK.md`: start a meeting on a provider configured wrongly and watch the indicator change
without the recording stopping.

Six mutations, each caught by exactly the test written for it:

```
live_state ignores a vanished pump          -> a_pump_that_vanished_without_a_word...
identity check becomes a presence check     -> a_late_ending_cannot_be_pinned_on_the_next_meeting
any session is my session                   -> a_late_ending_cannot_be_pinned_on_the_next_meeting
the tray rule forgets the new state         -> every_state_but_idle_is_a_running_session
stop formats its own sentence again         -> the_indicator_and_the_outcome_use_one_sentence
the new state serialises under another name -> the_states_serialise_as_the_frontend_reads_them
```

The `TranscriptSink` trait the KNEG-79 entry predicted this work would want was **not** needed, and
that entry has been corrected rather than left standing. The decisions that mattered turned out to
be expressible as free functions over plain values, which is the shape `pump_result`,
`close_recorder` and `failed_message` already had. `pump` still has no test coverage and still needs
none: it propagates its `Err` correctly, and what was wrong was what nobody did with it.

---

## 2026-08-31 (KNEG-37) — asking the matcher instead of describing it, and finding two more

On a Nordic, German or most other non-US layout, `@ $ € { [` are typed with AltGr, and **Windows has
no AltGr virtual key** — the keyboard layout synthesises left Control plus right Alt. So a
modifier-only chord of `Control+Alt` fires on every one of those keystrokes. Measured 2026-08-26 by
injecting exactly that pair and watching a dictation start.

Nothing downstream can separate the two, so this is not fixable at the hook. The fix is that
something says so, which is what was missing.

### The implementation choice that did all the work

The obvious way to decide whether an accelerator collides with AltGr is to ask whether it names
both a Control and an Alt. Two or three lines, and it is what the issue's own description suggests.

Instead, `keys::altgr_collision` **drives the real `ChordWatcher`** with the keys a real AltGr press
sends and reports whether it fired. The argument for it was drift: the matcher is the thing that
actually decides, several hundred times a second, and a separate predicate reasoning about modifier
names would be free to disagree with it — silently, in exactly the cases nobody wrote a test for.

It paid for itself immediately, twice.

**`Control+Shift` collides too.** Nobody predicted this and the name-based predicate would have
called it safe. AltGr's *left Control* arrives while Shift is already held, so the chord is complete
before the Alt is pressed. A user who binds `Control+Shift` — a far more ordinary choice than
`Control+Alt` — starts a dictation whenever they type a shifted AltGr character.

**And then the bigger one, which is not this issue.** Driving the same matcher with an ordinary
three-key shortcut, in the order a person presses it:

```
Control+Super    while pressing Ctrl+Win+Left  -> FIRES
Control+Shift    while pressing Ctrl+Shift+D   -> FIRES
Control+Alt      while pressing Ctrl+Alt+Del   -> FIRES
```

`Control+Super` is the **shipped default**, and `Ctrl+Win+Left` switches virtual desktop. A
two-modifier chord completes on the way to any longer chord that begins with the same two — rule 2
stops the longer chord *matching*, and nothing stops the shorter one *firing* as its prefix. That is
general, it affects the default, and fixing it means changing when a modifier-only chord fires, so
it is KNEG-115 rather than something to quietly fold in here.

### Two measurements, not one, and the second one is the layout

Whether a chord collides is a property of the chord. Whether the user can *make* that keystroke is a
property of their keyboard, and warning a US-layout user about a key they do not have is noise.

`kw_platform::keyboard_layout` asks `VkKeyScanExW` whether any character needs Control and Alt
together. **Not a locale table:** "Swedish" is not the fact, `'@'` needing Control and Alt is — and
the character found is carried into the warning, because *"this layout types '@' with Control and
Alt together"* is a sentence the reader can check against the keyboard in front of them and *"your
layout has AltGr"* is not. On this machine: present, `'@'`.

Three states rather than a boolean, for the reason `content_protection` has them: a platform that
cannot be asked must not answer "no". `Absent` suppresses the warning; `Unknown` still warns and
says it could not tell. Failing open, deliberately — a spare sentence costs a reader a moment, and
silence on a layout that does have AltGr is the defect.

### What is deliberately not warned about

**Standard accelerators.** `Control+Alt+D` goes to the system shortcut register rather than the
hook, and whether *that* also sees AltGr as Control+Alt has never been measured by this project.
Widely believed; unverified here; so not claimed on a screen. It is also the more common binding, so
leaving it out is a real gap rather than a tidy boundary — stated rather than papered over.

**A remedy.** A sided chord avoids AltGr entirely, because AltGr is *left* Control and *right* Alt
specifically: `LeftControl+LeftAlt` and `RightControl+Alt` both come back unaffected, and
`keys::Chord` already parses them. No settings field accepted a sided spelling — that was KNEG-35 —
so suggesting one would have been advice that could not be followed, and the caution stated the
problem and stopped. **KNEG-35 closed on 2026-08-31**, and the caution now names the escape,
computed from the colliding chord and re-checked against `altgr_collision` before it is offered.

### A mutation test that found the wrong reason

Four mutations, to check each part carries weight:

```
only the bare AltGr press modelled  -> 3 tests fail
Absent counts as possible           -> 1 test fails
Alt alone counts as AltGr           -> 1 test fails
the ModifierOnly guard removed      -> nothing fails
```

The fourth was the useful one. `a_standard_accelerator_is_not_claimed_about` passed with the guard
deleted, because `Chord::parse` refuses an ordinary key and had been doing all the excluding. The
guard was not useless — it excludes an `Invalid` accelerator, and `classify("Control+Alt+")` is
invalid (empty segment) while `Chord::parse` skips the empty segment and returns a perfectly good
`Control+Alt`, so without it a shortcut that does nothing at all would collect a warning about what
else it does. The test simply asserted the right outcome for the wrong reason. Fixed by testing the
case the guard is actually for, after which removing it fails.

### Where it shows

A third category on the Shortcuts section, beside `conflicts` and `unusable` and not folded into
either: those two mean the hotkey will not do its job, and a caution means it will, and will also do
it when nobody asked. `hotkey_set` returns the same sentence, because the moment to learn that
`Control+Alt` is AltGr is when you press Set. The mark is red and the prose is not —
`.row-detail.warn` is red *because every string reaching it is a failure*, and this one is the
opposite: the hotkey is registered, live and working, which is precisely why it fires when you type
`@`.

`cargo run -p kw-platform --example altgr_probe` re-runs both measurements on any machine.
---

## 2026-08-31 (KNEG-36) — the cheap fix would have destroyed the thing worth keeping

`knegiswhisper history list` rendered `id, when, provider, text`. A failed dictation has neither a
provider nor text, so it printed two dashes:

```
id  when                 provider  text
19  2026-08-26 09:51:11  -         -
```

The API had the answer the whole time — `/v1/transcriptions/list` returns `status` and
`errorMessage`, and the dashboard shows both. This was a renderer discarding what it was given.

### The obvious fix is wrong, and one code path proves it

Put the error message where the transcript would go. Four columns stay four, nothing widens, and the
row reads `19 … - provider returned 429`. It took reading `Dictation::fail` to see why not:

```rust
let (text, raw, provider, model) = match recovered {
    Some((text, raw, provider, model)) => (text, Some(raw), Some(provider), model),
    None => (String::new(), None, None, None),
};
```

A dictation that **transcribed correctly and then failed to paste** is recorded as `failed` with the
recovered text *and* a provider *and* a reason. That branch exists because the words are the half
worth keeping — its sibling comment says so outright: *"The text exists and only the paste failed,
so the user must be able to…"*. Writing the error into that cell would have thrown away precisely
what the recovery was added to save, and no test would have caught it, because no test had a
recovered failure in it.

So: **`status` becomes a column**, the transcript keeps its own, and the reason goes on a marked
continuation line where it competes with neither.

```
id  when                 status     provider  text
18  2026-08-26 09:50:02  completed  local     the quick brown fox jumps over the lazy dog
19  2026-08-26 09:51:11  failed     -         -
      ↳ provider returned 429
20  2026-08-26 09:52:40  cancelled  -         -
```

`cancelled` came along at no cost, and is the second half of the same defect: it also had no
provider and no text, so "I cancelled it", "it broke" and "the microphone heard nothing" were one
indistinguishable row. Three statuses, three answers.

### A note is not a column, and the reason is arithmetic

An error message is present on a small minority of rows and long when present. A sixth column would
be empty for almost every row and would push the transcript off an 80-column terminal for all of
them to accommodate a few. A continuation line costs a line only where there is something to say.
It is capped at 100 characters rather than the cells' 48, because a provider error is the one string
here whose useful half is usually at the *end* — an HTTP status, a rate-limit reason — and cutting
it at 48 keeps the boilerplate and drops the fact.

One table renderer, not two: `rows` now delegates to `rows_noted` with a closure that never returns
a note, so the four callers with nothing to add are untouched and the width arithmetic exists once.

### `history get` had the same defect, worse, and is fixed differently

It rendered `data.text` alone. For a failed row that is `""` — so the command exited zero and
printed **a blank line**. Worse than two dashes: with `list` there is at least a row to notice.

It is *not* fixed by printing a report, because printing the transcript alone is the command's job:
`knegiswhisper history get 3 > note.txt` must write a file with nothing in it but the words, and
`end_to_end.rs` pins that with `assert_eq!(stdout.trim(), "three")`. So it prints the transcript
when there is one and the status and reason when there is not.

**The limit that leaves, stated rather than discovered:** a recovered failure has both, and `get`
prints only the transcript. The clean answer is the reason on stderr and the words on stdout, which
needs `dispatch`'s `(Value, String)` to become a three-tuple across fifteen arms — too much churn
for one line of output when `list` already shows that row in full. Written into the doc comment
rather than left as an accident.

### Proven by mutation, and by driving the real socket

The renderer's own tests build JSON by hand, which proves the table *can* show a status and says
nothing about whether the server sends one. So `end_to_end.rs` gained a case that records a real
failed row, starts the real server, and runs the compiled binary — the two halves of the claim
checked against each other rather than separately.

Each part of the fix was then removed in turn to confirm a test breaks:

```
the status column removed      -> 2 tests fail
the continuation line removed  -> 5 tests fail
history get back to data.text  -> 2 tests fail
```

Not a redaction concern: the string is the one the dashboard already renders through
`outcomeLabel`, and credentials live in `kw_security::Secret`, whose `Display` is `<redacted>`, so
a key cannot reach an error message in the first place.

---

## 2026-08-31 (KNEG-104) — the fourth instance, found by the gate written for the first three

Three defects in this repository have had one shape, and each was found by a person reading a
screen rather than by anything automatic:

1. Four hotkeys that registered and dispatched nowhere.
2. `history.keepRawText`, hardcoded `false` at the only real call site, under a comment calling it
   opt-in (KNEG-98).
3. `history.enabled`, honoured before every history row and settable only by editing SQLite by hand
   (KNEG-99).

**Why the tests were no help, which is the whole point.** Every one of those settings had a key, a
default, and a passing unit test. A test sets the value directly — so it exercises the branch and
never asks whether anybody can reach it. Three green suites and three settings nobody could change.
That is not a gap in coverage; it is a question the tests were not shaped to ask, and the fix is a
different kind of check rather than more of the same kind.

`config/settings-keys.json` plus `tools/settings-audit/scan.mjs` is that check, in the contracts
job beside the parity gate and the domain scanner.

**It found the fourth instance on its first run.** `meetings.detect` — the allow and deny lists
deciding which running applications count as a meeting — has a `#[tauri::command]` that writes it,
registered in `generate_handler!`, with an IPC wrapper and a dev fixture, and **no screen calls
it**. Everything except the control exists. Filed as KNEG-114 and declared `reachable: false` with
a note, so the gate stayed green while the gap stayed visible — the same treatment the parity gate
gives its unreachable integrations, and for the same reason: a backlog printed on success is read,
and a red gate that is red every day is not. **Closed on 2026-08-31**; the backlog is now empty, and
the attempt to break the new control found that this check had been satisfied by an import all
along — see the KNEG-114 entry above.

### Two design decisions that decide whether it means anything

**The generic writer cannot count as a writer.** `commands::settings_set(key, value)` writes
whatever key the renderer names. Counting it would make the gate pass for every key ever added,
which is a check that reports success by construction. The set of such commands is *computed from
source* — a command whose key argument resolves to a renderer-supplied expression — rather than
hardcoded, so a second generic writer would be caught the day it is added rather than the day
somebody remembers this paragraph. Naming one in `writtenBy` is the `generic-writer` violation.

**An unresolvable key expression is a violation, never a skip.** The scanner resolves four shapes:
a literal, a `const NAME: &str`, a small `fn -> &'static str` match (how the calendar keys are
written), and a declared derived family (the five `hotkey.*`, built by `format!` in another crate
and pinned there by a named test this gate resolves). Anything else fails. A scanner that quietly
ignores the shape it does not understand reports green on exactly the key nobody can change — the
defect it exists to catch, one level up. That is not hypothetical here: rule 5 of the parity gate
had degenerated into a non-empty-string test and passed for sixty-four entries before rule 7 was
added, which is the same failure and is why this one was written to fail loud instead.

### Attribution, and the limit that came with it

A write is attributed to the last function declared at or before it. This is not a call graph and
does not pretend to be — a key written *only* by a helper the command calls would read as unwritten
and fail. That direction is the safe one: it is loud, and the fix is a sentence rather than a
silent pass. Measured before relying on it: of the production writes on the committed tree, every
one sits directly inside a command except calendar's OAuth bookkeeping and
`local_asr::clear_selection`, and the calendar pair are declared `internal` on their own merits.

The same attribution is why test code needs no special handling. A `#[cfg(test)]` function is never
a `#[tauri::command]`, so a test setting a value directly — the exact thing that hid all three
original defects — cannot count as the way a user changes it. Nothing had to be stripped for that
to hold; it falls out of asking the right question.

### Reachability is resolved to a component, not to a string

A key claiming `reachable: true` names a surface in `config/ui-surfaces.json`, and that surface's
component must use the IPC wrapper for one of the key's writers. Naming a screen is not enough —
which is precisely how `meetings.detect` was broken, and was the reason that key failed the check
while every other meeting setting passed. (*Use*, not *call*: what "not enough" means was itself too
weak until KNEG-114 — an import counted. See that entry.) Two surfaces were added to the registry to make this
sayable, `Dictation > Shortcuts` and `Dictation > History`, both real sections of `Dictation.tsx`
that had never been declared because no integration entry happened to name them.

**What the gate does not claim.** That a key changes behaviour, or that anything is wired behind
it. All five `hotkey.*` keys are writable from `Dictation > Shortcuts` and four of the five actions
still have no handler; `commands::hotkeys` reports that separately as an `UnhandledAction`. This
answers one question: can a user change the value at all.

### Proven by neutering, not by passing

Twenty-two self-tests, every case mutating the real committed inputs one at a time; the first two
reconstruct KNEG-99 as it actually stood. Then each of six rules was disabled in turn and the suite
re-run, to confirm a test breaks rather than assuming it would:

```
unwritable-key                  -> a test fails
unreachable-writer              -> a test fails
unresolvable-key-expression     -> two tests fail
command-does-not-write-the-key  -> a test fails
generic-writer                  -> a test fails
undeclared-writer               -> a test fails
```

A gate against "a test passed and proved nothing" that had only ever been run green would be the
same mistake a third time.

### Corrected in passing

- `getSettingsKeys`'s doc comment in `ipc.ts` said it returned *"every settings key Rust will
  accept, so a screen cannot invent one"*. It returns the keys that currently have a stored row, so
  a key sitting at its default is absent — and the command accepts any key `kw_storage::settings`
  does not reject as credential-shaped. The three generic settings wrappers also have no caller,
  which is now stated where somebody would otherwise reach for one.
- `config/ui-surfaces.json`'s note for `Settings > Transcription > Local` still said the screen had
  not been extended to install or select the Parakeet models. `121dc4c` added that selector and
  flipped both manifest entries to `reachable: true`; the note was three commits stale.

---

## 2026-08-31 (KNEG-93) — the residue that stopped being residue when the cost inverted

`is_private_host` carried three gaps recorded as *accepted* rather than missed. Two of them are
closed now, and the reason to reopen them was not that anything new was found. It was that the
decisions had been made against a cost that no longer applies.

**The inversion, which the issue stated and is worth keeping.** Before the SSRF fix, a false
negative in this predicate meant a plaintext request to that address was *refused* — the plaintext
arm only allows what the predicate calls private, so a miss lost permission rather than gaining it.
After the fix, the identical false negative means an HTTPS or WSS request is *allowed*, because the
private check is now what refuses it there. **The same class of gap that used to fail closed now
fails open.** Every one of these was accepted while it failed closed.

### Closed as a family, which is what the note itself asked for

Each embedding had been noticed separately — IPv4-translated during the review, NAT64 and 6to4
raised unprompted by the re-reviewer afterwards — and each was accepted on the same argument: the
prefix is not routed on an ordinary host, so a `connect()` fails rather than arriving.

That argument is about the *host's* configuration. It stops holding the moment a machine has 6to4 or
a NAT64 resolver, and nothing in this process can see whether it does. The recorded decision was
that if the family were ever closed it should be closed by enumerating the RFCs rather than by
adding a prefix each time somebody spots one, and `embedded_ipv4s` is that enumeration: IPv4-mapped,
IPv4-compatible, IPv4-translated, NAT64 well-known, NAT64 local-use, 6to4, Teredo.

Two things about it were not obvious going in:

- **Teredo carries two IPv4 addresses**, not one — the server in the clear at bits 32..64 and the
  client at bits 96..128 XORed with all-ones. Either being private refuses the address, because a
  packet to it involves both hosts. That is why the function returns `[Option<Ipv4Addr>; 2]` rather
  than an `Option`.
- **The NAT64 local-use prefix is not laid out the way the well-known one is.** `64:ff9b::/96` puts
  the address in the low 32 bits; `64:ff9b:1::/48` follows RFC 6052 §2.2, which splits it around a
  reserved octet — sixteen bits at 48..64 and sixteen more at 72..88. Reading four contiguous octets
  parses fine and decodes a different address than the gateway will.

### The tests state the bits, and were checked by breaking the code

Both of those layouts are wrong-in-a-way-that-still-works hazards, and a test written from the same
misreading as the implementation proves nothing. So the addresses are written out in hex, the
decoded value is asserted exactly rather than only its privateness, and four deliberate mutations
were run against the finished tests:

```
NAT64 /48 read as four contiguous octets   -> CAUGHT
Teredo client not XORed                    -> CAUGHT
6to4 read from the wrong offset            -> CAUGHT
SIIT arm removed                           -> CAUGHT
```

Without the exact-value assertions the first two would have passed: in a NAT64 `/48` and a Teredo
address there are enough nearby zero octets that a wrong offset still decodes *something* private.

### The limit that remains, and it is real

RFC 6052 permits a **network-specific** NAT64 prefix of any value at `/32`, `/40`, `/48`, `/56` or
`/64`. Only the well-known and local-use prefixes have fixed values, so a site running NAT64 on its
own prefix is invisible to this. Seeing it would mean reading the host's resolver configuration,
which is the same class of problem as DNS rebinding — and DNS rebinding stays out of scope for
exactly the reason it always has: the check runs against the literal host at validation time and has
no view of what the name resolves to at connect time. That is the problem that withdrew URL import
(KNEG-87), and it is not solved in passing.

### And the small one

`blocked_hosts()` lowercased configured vendor hosts and did not strip trailing dots from them, while
`is_blocked` stripped them from its input. No entry in `config/forbidden-domains.json` has one, so
this was a footgun for whoever next edits that file rather than a live hole. Closed anyway: an
asymmetry that costs one line to remove is not worth keeping, and the test asserts the property over
whatever the file happens to contain rather than over today's entries.

---

## 2026-08-31 (KNEG-112) — asking whether a GitHub asset can be pinned, and finding it cannot

KNEG-103 pinned all 45 Hugging Face URLs to a commit and left two archives behind: the Parakeet
models, which are assets in k2-fsa's rolling `asr-models` GitHub release. The issue filed for them
opened with three directions and said, in as many words, that the first task was a question rather
than a fix and **nobody had looked at any of them.** So this is what looking found.

### (a) Dated immutable tags — dead, measured

k2-fsa publishes plenty of versioned releases: `v1.13.6`, `v1.13.5`, twenty-odd `v1.12.x`, each with
280–340 assets. It looked promising for about a minute.

They carry **library binaries and no models.** `v1.13.6` has 283 assets and **zero** whose name
mentions `parakeet` — `sherpa-onnx-1.13.6.aar`, `sherpa-onnx-jvm-1.13.6.jar`, and so on. Every model
archive lives in `asr-models`, a tag created 2023-11-20 that now holds **498 assets** and is added to
continuously. There is no dated release to move to because the models were never in one.

### (b) The Hugging Face mirror — real, and a different artifact

`csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` exists, published by sherpa-onnx's own
maintainer, so `resolve/{sha}` is available in principle.

It holds the model **unpacked**: a 652 MB `encoder.int8.onnx`, a decoder, a joiner, `tokens.txt` and
four test wavs. Not the 487 MB `.tar.bz2` this application downloads. Switching would mean replacing
one archive fetch with a multi-file fetch, discarding the extraction path and with it
`maxExtractedSizeBytes` — the decompression-bomb ceiling KNEG-100 and KNEG-102 were about — in
exchange for **no integrity gain**, because the digest is already measured. A rewrite that trades a
working defence for a URL shape is not an improvement.

### The fourth direction the issue did not know about, which also fails

GitHub gives every release asset an id, and `api.github.com/repos/{repo}/releases/assets/{id}`
serves that exact upload — measured: `302` to `release-assets.githubusercontent.com`. It looks
exactly like the `resolve/{sha}` analogue.

**It is not one, and the reason is the whole finding.** Git keeps old commits, which is why pinning
one costs upstream nothing and keeps us working when `main` moves. GitHub does *not* keep old
assets: a name cannot be overwritten, so replacing an asset means deleting it and uploading again,
and the old id goes with the deletion. An id-pinned URL therefore turns a swap into a `404` where
the name-pinned URL turns it into a digest failure. **Both block the install.** The pin would look
like KNEG-103's and buy nothing.

*Reasoned, not measured.* Nothing here can make k2-fsa replace an asset to watch what happens to the
id, so this rests on how GitHub's release API is documented to behave and not on an observation.

### What is actually there, and it is worth having

**GitHub's release API states a `digest` and a `size` per asset.** One request returns all 498. And:

```
parakeet-tdt-0.6b-v3       sha256:5793d0fd…eafb16bf   487,170,055
parakeet-unified-en-0.6b   sha256:99f63605…9a76e150   501,350,460
```

Both digests and both sizes match the committed pins **to the character**. That is the same shape as
`lfs.oid` — the publisher's stated digest, over the same channel as the bytes — and it is
independent corroboration of a measurement this project made by downloading, at no bandwidth cost.

`--verify-stated` reads it weekly now, beside the Hugging Face trees. Two hosts, one verb, and the
success line says which of them was which: for these two the stated digest is **weaker** than how
they were pinned, since their bytes were hashed here, so agreement means the asset has not been
swapped and not that the bytes are still what we hashed. Only the download proves the second thing,
and the download still runs.

### So the URL half is declined, and that is a result

The issue allowed for it: *"the honest answer may be that the digest is all there is, and this
closes as declined with the reasoning written down — which is a better outcome than an issue that
sits open implying somebody forgot."* It is, and it does. What changed is that the reasoning is now
three measurements rather than an assumption, and the gap it leaves is watched weekly instead of
only at install.

---

## 2026-08-31 (KNEG-86 / KNEG-85) — the gate that could not check the one thing it was for

`verify-parity.mjs` refuses a `reachable: true` claim unless the component file
exists and renders its `data-surface` marker. That is the standard it holds UI
surfaces to. A `kind: "documentation"` entry was held to nothing comparable: the
rule checked that it **named** a target and stopped there.

So `developer:agent-skills` carried `status: "ported"` with
`target: "docs/agent-skills/"` for a twenty-task run, against a directory that
had never existed, and no gate in this repository could have said so. It was
found by hand, by the audit that was looking for exactly that pattern one step
further along.

### The exemption was right and the hole was next to it

Documentation carries no code, so the backend and UI requirements genuinely do
not apply. The mistake was the `continue` that followed: nothing took their
place, which made a documentation entry the one kind that could assert work was
done with nothing checking. It gets its own equivalent now — if the status is in
`ACTIVE`, the target has to be there.

**Existence and content.** An empty `docs/agent-skills/` satisfies "the
rewritten documentation lives here" no better than a missing one, and is the
same hole one commit later.

### Injected, and failing closed

`hasTarget` is a parameter, the way `readComponent` already is, because a rule
that can only be run against the committed tree is a rule nobody can prove
bites. The file's own doc comment already made that argument: *"this tree is
clean" and "the rules work" are different claims, and only the second one keeps
working after a refactor.*

Its default is `() => false` — refuse every target. A caller who forgets to
inject it gets a loud failure rather than a silent pass, which is the direction
that matters for a check whose entire job is catching a claim about something
that is not there. There is a test for the default, because a fail-closed
default nobody exercises is an assumption rather than a behaviour.

### Proved by removing the thing

The strongest evidence is not a unit test. With `docs/agent-skills/` moved
aside, the real gate exits **1** with:

```
documentation-target-missing (1)
  developer:agent-skills: status "ported" claims the rewritten documentation is
  at "docs/agent-skills/", which does not exist or is empty
```

and exits 0 with it restored. That is the original defect, reproduced against
the fix.

### And then the documentation, which is the point (KNEG-85)

`docs/agent-skills/` now holds `knegiswhisper-api/SKILL.md` and
`knegiswhisper-cli/SKILL.md`, and the manifest entry says `ported` again — a
claim something now verifies.

Two things about their content are deliberate:

- **No hosted endpoint appears in either**, and neither says what they replaced.
  The manifest's `upstream` array is where the provenance belongs; a skill that
  spends a paragraph on a service that is not there teaches an agent about the
  wrong system.
- **Every shape in them was read out of the code that serves it** — the route
  table in `server.rs`, the request types in `wire.rs`, the `clap` definitions
  in `knegiswhisper/src/main.rs`, the `TOOLS` list in the MCP crate. Not one
  endpoint was described from a memory of what an API like this usually does.

And the limit is stated in the files themselves rather than left for a reader to
discover: **no MCP client has ever connected to `knegiswhisper-mcp`** (KNEG-91).
The protocol handling is unit-tested and has never had a real client on the
other end, so the skill tells the agent to believe the wire over the document if
they disagree. A skill that overstates its own confidence is the same defect
this pair of issues is about, one layer up.

---

## 2026-08-31 (KNEG-109) — a ceiling that cost something, and did not say what

`deepgram_socket` bounds how much transcript one session retains: 16 MB, or 10 000 events. That
bound is right — provider responses are outside the trust boundary, and session-long retention has
to be limited by something other than the provider's good behaviour. What was wrong was every part
of what happened when it was reached.

```rust
if !budget.reserve(text.len()) {
    tracing::warn!(?source, "the provider exceeded the transcript session budget");
    return;
}
```

### One `return` doing three kinds of damage

**It stopped the reader, not the retention.** The meeting kept recording, the provider kept sending,
the socket stayed open, and nothing further was transcribed. What the ceiling exists for is bounding
what is kept, and dropping the text does that on its own; ending the reader is a separate act
nobody asked for.

**It switched off KNEG-79's fix for the rest of the meeting.** This is the part that was not visible
when the issue was filed. A provider error frame arriving after the ceiling has to reach
`SessionFault` — that is the whole of the change landed hours earlier — and a dead reader cannot
record one. So the budget quietly reintroduced the silence, on the client where the wire shape is
believed rather than confirmed.

**It picked a capture at random.** The budget is shared through an `Arc`, so whichever of the two
readers happened to hit the ceiling first was the one that died and the other carried on. A meeting
could end with the microphone transcribed and the system audio not, decided by arrival order, with
nothing recording which.

And `deepgram::transcript` hardcoded `gaps: 0`. `MeetingTranscript::gaps` exists so that *"a
transcript with a hole in it must not look complete"*, and `keep` in `meeting.rs` appends a
paragraph to the saved note when it is non-zero. A budget-exhausted session had a hole and reported
none.

### Counted, not fatal

The issue's own reasoning was that counting is probably right and ending is probably wrong — a
16 MB transcript is a long working meeting, not a failure, and failing it at the ceiling would
discard a good transcript. That is what landed. `FaultKind` gained nothing; the session does not
end. The reader `continue`s, the text is dropped, and the stretch is counted.

### A gap is a run, not a frame

`TranscriptBudget` counts transitions into refusal rather than refusals. Counting per frame would
report a number nobody could act on — a long meeting past the ceiling would claim thousands of
holes where there is one.

Two details make that more than a detail:

- **A refusal is not final.** The byte ceiling is a total, so a short event can still be admitted
  after a long one was turned away. Two holes with transcript between them are two holes, so the
  flag had to close when something got through. (The *event* ceiling was final once reached, since
  every event cost one for good.) Since 2026-12-28 both limits are on what waits, and the flag
  closes when everything waiting was taken (KNEG-745).
- **One flag per capture, not one per session.** The microphone can be dropping while the system
  audio is still being admitted. A single shared flag would end the microphone's stretch on the
  strength of somebody else's frame, and the two captures are not the same hole.

`reserve` returns `Reserved::{Room, NoRoom { opens_a_gap }}` rather than a `bool`, because the
caller has to do something different for the first refusal of a run than for the rest of it: one
`warn!` per stretch. Per frame it would be the loudest line in the log for the remainder of the
meeting.

### The sentence on the note was true and is now only half true

`keep` said: *"N stretch(es) of audio were never transcribed: the transcriber could not keep up with
the meeting."* Accurate while the only source of a gap was `local::LocalWindowProvider`, which
counts a sustained deficit — the model falling four hops behind and skipping to live. A budget gap
is not that. It is this application's own retention ceiling on a very long session, and there is
nothing the transcriber could have done faster.

So `gaps` now has two producers and one number, and the number does not say which. Both the field's
doc comment and the note's sentence name both possibilities rather than asserting one. Carrying the
cause properly would mean `gaps` stops being a `u32`, which is a change to a serialized type for a
distinction nobody has yet needed to act on — recorded as the trade rather than made silently.

### What is not verified, and it is most of it

No key for Deepgram exists on any machine this project has touched, so none of this has run against
a real provider (KNEG-53, KNEG-56). Reaching 16 MB of transcript needs a very long meeting on a
service nobody can currently connect to. The budget arithmetic and the gap counting are unit-tested
against the real `TranscriptBudget`; the reader's behaviour around them is read from the code.

---

## 2026-08-31 (KNEG-110) — a field that carried two facts, and only one of them stayed true

`LocalApiRuntime` stored the `Permissions` that `discovery::write` returned and showed that value
for as long as the application ran. Both settings screens rendered a claim about the past as a claim
about the present: anything with write access to `~/.knegiswhisper` could widen the access list a
second after start, and neither screen would say so until the next launch.

### The shape of the mistake is worth naming, because it is not "forgot to refresh"

One field held two facts:

```rust
/// The permissions the discovery file actually ended up with.
permissions: std::sync::RwLock<Option<Permissions>>,
```

The `Option` meant *is the API running* — the file is deleted on stop, so `None` is the honest
answer then. The `Permissions` inside it meant *what the file grants*. Only the first of those stays
true on its own. And the confusion was load-bearing rather than theoretical: `integrations.rs` asked
`permissions_snapshot().is_some()` **twice**, reading a permission verdict to learn something that
is not about permissions. An idiom like that is what makes a staleness bug easy to walk past.

So the fix is not a refresh call bolted on. The field becomes `discovery_written: AtomicBool` —
"there is a file" and nothing else — and the value is read when it is asked for. `is_running()` is
its own method now, so the two questions are asked separately.

### `discovery::inspect`, extracted rather than written

`write` already ended with exactly the read this needed:

```rust
let file = file_acl::verify(path, PathKind::File);
match parent { Some(p) => file_acl::combine(&file_acl::verify(p, PathKind::Directory), &file), … }
```

That expression is now `discovery::inspect`, and `write` ends by calling it. Extracting rather than
re-writing matters here more than usual: the verdict a caller gets after a write and the verdict it
gets from a later re-read have to *be* the same judgement, not two judgements that agree today. The
directory's verdict gating the file's is the part that would have drifted first — it is the
non-obvious half, and it is the half a second author would most likely leave out.

`the_read_back_describes_the_file_the_caller_is_told_about` already reconstructed the expression
independently and asserted `write` matched it. It keeps doing that, and gained one line asserting
`inspect` matches too, so the test now pins both the value and the fact that there is one copy of it.

### Read, never re-apply

Deliberate, and the reason is written at the call site. Silently repairing an access list somebody
changed on purpose is its own kind of surprise, and it would make the function unusable for what it
exists for: a status screen has to be able to *describe* a bad state without altering it. So the
application will tell you the token file has been widened. It will not quietly narrow it again.

### No cache, and that is a measurement rather than an omission

Two `stat` calls on Unix, two `GetNamedSecurityInfoW` calls on Windows, against a path already in
the filesystem cache. The issue suggested a short cache might be wanted because this is a UI refresh
path — but `useRefresh` has no timer. It fetches when a screen mounts and when something asks it to.
A cache would have added a staleness window, in the function whose entire purpose is removing one,
to fix a cost nobody is paying.

### The regression test, and why it deletes rather than widens

`the_verdict_is_re_read_rather_than_remembered` removes the discovery file behind the runtime's back
and asserts the verdict changes. Deleting is the one way to change what an access list says that
works identically on every platform, and this machine is Windows.

The case the issue actually described — a file that still exists and now grants more — is
`a_mode_widened_after_start_is_reported`, a `#[cfg(unix)]` test that chmods to `0644` and requires
`Wider { mode: 0o644 }`. It does not run here. It runs on CI's `contracts` job, which is
`ubuntu-latest` and is the only place the whole of this file is compiled — the same asymmetry
KNEG-111 is about, pointing the other way for once.

---

## 2026-08-31 (bench) — the install button that could only ever work once

The first person to press *Install* on a whisper model found nothing happened. No `ggml-base.bin`,
no `.partial`, no error worth acting on. The same session installed a 1.3 GB GGUF without trouble,
which is what made the cause findable.

### What it was

`local_model_install` installed the server sidecar **unconditionally** before the model:

```rust
kw_sidecar::install(&local.policy, spec, asset, &sidecars.path, ...).await?;
let installed = models::install(&local.policy, model, &models_dir.path, ...).await?;
```

`kw_sidecar::install` ends by replacing the sidecar directory, and `resume_last_used` has already
started `whisper-server.exe` out of that directory by the time anybody presses anything. On Windows
a directory holding a running executable cannot be removed, so `remove_dir(&final_dir)` failed, the
`?` returned, and the model was never fetched.

**So the button could only work when no whisper model was in use — which is to say, once.** After
the first install there is always a model to resume, so there is always a server running out of the
directory the next install has to replace.

### Measured rather than reasoned

The mechanism was checked on this machine rather than taken from memory, because "Windows locks
running executables" is the kind of thing that is true in outline and wrong in the detail:

- `remove_dir_all` on a directory holding a running `.exe` → **`WinError 5`, Access is denied**,
  reported against the `.exe` itself.
- `rename` of that same directory → **succeeds.** Windows denies delete on the image file, not
  rename of a parent. Worth writing down; it is the escape hatch if a real upgrade path ever needs
  one.

A first attempt at this measurement used `timeout.exe`, which exits immediately with no console
attached, and reported "no lock". It proved nothing and would have sent the diagnosis the wrong way.
The second used `ping -n 40`, confirmed running in the process list before the deletion was tried.

The failed run had also left its own evidence: `sidecars/whisper.incoming` holding a complete,
verified, extracted copy of the sidecar that never got promoted — exactly the state the code leaves
when it fails between extraction and the swap.

### The fix was already written, in the file next door

`local_llm_install` in `local_llm.rs` has always guarded the same call:

```rust
let installation = kw_sidecar::locate(SIDECAR, asset, &search_path, &kw_sidecar::RealFs);
if installation.executable().is_none() { kw_sidecar::install(...).await?; }
```

That is why the GGUF installed on the run that the whisper model failed. The whisper path now does
the same thing, through a named `sidecar_needed` so the judgement is testable — the command takes an
`AppHandle` and is untestable by construction, the same reason `check_importable_file` and
`import_pick_dialog` exist. Three tests: installed skips, missing installs, and **`Incomplete`
installs**, which is the case with the judgement in it — a directory with no executable is an
interrupted extraction, nothing is running out of it, and replacing it is safe.

### Skipping loses nothing, and that is worth arguing rather than asserting

The unconditional call looks like a way to keep the sidecar current. It never was. It can only
succeed when no server is running, which is only the first install, when there is nothing to
refresh. Every later call failed outright rather than updating anything.

But the gap it appeared to cover was real and, for a day, had nothing covering it: the installed
whisper sidecar dated from 2026-08-25 and the pinned archive had since gained `bench.exe` and
`command.exe`, so it was measurably behind. Filed as **KNEG-113** with the rename measurement, and
**closed on 2026-09-01** — see that entry. The displaced-directory scheme guessed at here was the
one rejected: a later probe found that renaming a running install aside does not make it deletable
either, so the cleanup story it needed was worse than it looked.

### The other finding: two documents told a person to hold a chat

`docs/BENCH_CHECK.md` and `docs/BUILD_PLAN.md` both instructed the reader to install a local LLM and
*hold a chat*. **There is no chat.** The application has thirteen views, none of them a chat;
`config/ui-surfaces.json` has no such surface; the chat agent is phase 10 (KNEG-74).

The local LLM has one consumer, dictation cleanup, and the path is built: `Settings > Local models`
→ *Use this model*, then `Settings > Intelligence` → the **local model** route, then dictate.
`reasoning.rs` already says so on screen — *"no local model is running. Start one under Local
models."* Only the instruction was wrong, and an unrunnable by-hand step is worse than a missing
one: it reads as a defect in the application rather than in the sentence.

---

## 2026-08-31 (KNEG-103) — 45 URLs stop naming a branch

Every model this application downloads was fetched from
`https://huggingface.co/{repo}/resolve/main/{file}`. `main` is a branch pointer. The bytes behind it
change whenever the publisher pushes, and as of earlier the same day every one of those 45 objects
carried a digest measured against the bytes that were there *then*.

So the defect was not that a re-upload would go unnoticed. It was that a re-upload would be noticed
in the worst possible place: at the end of a nineteen-gigabyte download, in front of a user, as an
integrity error they cannot get past, caused by somebody else's routine publishing.

### It was not theoretical, and the measurement says how far from it

`node tools/model-pin/pin.mjs --revisions` reads `/api/models/{repo}` for all thirty-seven
repositories — 36 GGUF plus `ggerganov/whisper.cpp`. Of the thirty-seven, **twenty-one last moved
during 2026, and four moved on 2026-08-24 — seven days before the digests were taken.** The four are
LiquidAI's LFM2.5 repositories.

Nothing had moved *since* the pins: all 39 stated digests and all 39 lengths still agreed, and the
two whisper digests spot-checked during the design pass came back byte-identical to what was
committed. The pins were correct. They were also one push away from not being, on a table where four
rows had changed inside the previous week.

### Where the revision lives, and why not beside the digest

One entry per **repository**, not per object. `HF_REVISIONS` is keyed on `owner/name`, so the six
whisper models share one row and the thirty-nine GGUF objects fill thirty-six. A revision is a
property of the repository at a point in time; a per-object copy would be six identical strings that
could go inconsistent, and there is no state a reader could make sense of where two files in the same
repository are pinned to different commits by accident.

The table sits in the generator beside `WHISPER_PINS`, `SHERPA_PINS` and `LOCAL_LLM_PINS`, for the
reason all three of those are there: `config/upstream-integration-baseline.json` is a frozen record of
what upstream had and must not gain fields we invented, and `config/provider-registry.json` is
generated, so anything hand-edited into it dies at the next regeneration.

### Two families, two mechanisms, one table

The whisper URL is *stored* — upstream's baseline supplies it whole — so the generator rewrites the
revision into it on the way out. The GGUF URL is *composed* in `local_llm.rs` from `hfRepo` +
`fileName`, so it gained a third part. Same pin, two paths, and the difference is a fact about where
each URL comes from rather than a choice.

`parseHfUrl` is exported from `tools/model-pin/pin.mjs` and imported by the generator. That is a real
coupling between a build gate and an audit tool, taken deliberately: the generator rewrites those
three parts and `--verify-stated` reads them, and two regexes for one URL shape would have drifted
apart on the first publisher who put an object in a subdirectory — which several already do, for
multi-part quantisations.

### `revision` is a required field, and `sha256` is not

`LocalLlmModel::sha256` is an `Option`, so a model added before anybody spends the bandwidth degrades
to a size check. `LocalLlmModel::revision` is a plain `String`.

The asymmetry is the point. A missing digest degrades to a weaker check that is still a check. A
missing revision would degrade to `main`, which is not a weaker version of this fix — it is the
defect, reintroduced silently, for one model out of thirty-nine. So the generator refuses to emit a
model without one, and a registry that somehow reached the Rust without it fails to deserialise
rather than quietly floating.

Four guards, each one run against a deliberately broken table before being trusted:

- a repository with no `HF_REVISIONS` entry dies **naming the model that needed it**, not just the
  repository;
- a revision that is not 40 lowercase hex dies, with "re-read it; do not hand-correct it";
- a revision no model downloads from dies as a typo — the same guard the three pin tables carry;
- every shipped whisper URL is re-parsed after the rewrite and must name a commit. `pinnedHfUrl`
  lets a non-Hugging-Face URL through untouched, which is right — there is nothing there to pin —
  and this is what stops that from becoming a quiet way back to a floating reference.

### What this is not

**It is not a stronger integrity claim.** The digest is what proves the bytes; a revision only decides
which bytes were promised. Nothing here defends against a compromised huggingface.co any better than
before — one host still serves both the object and, for thirty-two of the thirty-nine, the `lfs.oid`
they are checked against.

What it removes is a class of spurious failure. What it adds is that the URL and the digest now
describe the same object *by construction* rather than by nobody having pushed yet.

### `--verify-stated` was asking the wrong question and is now asking a better one

It read each repository's tree at `main`. That answered "has the publisher re-uploaded", which was
the right question while the URL pointed at `main` and is the wrong one now — a push cannot reach a
pinned commit, so the answer stopped being about anything the installer would fetch.

Reading the tree at the *committed* revision asks something nothing else in the workspace checks:
**do the digest and the revision committed beside each other describe the same object?** Those two
numbers are measured in different runs by different code and could drift apart with nobody noticing.
It also catches a pinned commit that has stopped resolving — a force-push, or a repository going
private — which would break every install of its models.

A second half reports which repositories have published past their pinned commit, and **does not
fail on it**. Upstream publishing is normal, and that is now the whole point: a weekly job that went
red every time a publisher pushed would be ignored by the second month. It is news about pins worth
revisiting, printed as such.

The tree cache is keyed on repository *and* revision, in the tool and in the Rust test both. One
revision per repository is how the table is built, and a cache that assumed it would read the wrong
tree, silently, the day that stopped holding.

Measured after the change: **39 objects, 36 tree requests, all matching at their pinned commits; no
repository has moved past its pin.** The two `#[ignore]`d Rust tests agree — 39 HEADs at
commit-pinned URLs and 36 tree reads, in nine seconds.

### What is still hanging off a moving reference

The two Parakeet archives. They are GitHub release assets in k2-fsa's rolling `asr-models` tag, where
an asset can be replaced under the same name, and there is no commit-sha equivalent to reach for.
Their digest is the only thing that would notice a swap, and the weekly `--verify` is what runs it.
That is unchanged by this and is recorded in `docs/PLATFORM_SUPPORT.md` rather than left implied by a
fix that did not cover them.

---

## 2026-08-31 (KNEG-34) — the token file finally gets a DACL, and the read-back moves

`discovery::restrict_file` was a no-op under `cfg(not(unix))`, so the local API's bearer token sat
in a file with whatever ACL the profile directory carried. Measured three times on the same machine
across five days — 2026-08-26, 2026-08-31, and again immediately before the fix landed — and
identical every time: two trustees with Modify who were neither the user nor administrators, every
entry inherited, `DC` (delete-child) on both of them so the file could also be deleted and replaced.
A pass on 2026-08-27 had fixed only the *reporting* of that gap. This is the gap.

The reasoning is more interesting than the outcome, which is three `icacls` lines.

**Owner + SYSTEM + Administrators, not owner-only.** The obvious target is a DACL granting only the
user. It is the wrong one. An administrator can take ownership of any object and re-grant themselves
anything, so excluding them costs backup and repair tooling real breakage and buys a strictness that
does not exist; and the project brief forbids attempting to bypass administrator controls in the
first place. What was actually worth removing was the *unexpected* trustees and the inheritance that
kept handing them down — which is exactly what the old code comment falsely claimed the inherited
ACL already gave. So "confirmed" on Windows is a deliberately narrower claim than "confirmed" on
Unix, and the settings label still says an administrator can read the token. Stating a smaller true
thing beats stating a larger one that is not.

**The grant comes from the process token, not from the object's owner.** `GetNamedSecurityInfoW`
returns the owner in the same call, and using it is the obvious shortcut. On a machine whose policy
makes `BUILTIN\Administrators` the owner of objects an elevated process creates, that shortcut
produces a DACL listing Administrators and *not* the user — and a later non-elevated run cannot read
its own file. Silent, and only on machines with that policy, which is the worst combination. So the
grant is `OpenProcessToken`/`TokenUser`. The owner is still read back and still judged: an owner
outside the three holds `WRITE_DAC` and can re-grant itself, so it counts as an extra trustee
whether or not it has an entry of its own. On this machine the token user is `S-1-12-1-…`, an Azure
AD SID rather than the `S-1-5-21-…` a hardcoded guess would have reached for.

**The DACL survives the rename — measured, not reasoned.** `discovery::write` restricts a temporary
and then `fs::rename`s it into place. The argument that this is safe (a move within one directory on
one volume preserves the file object and its descriptor; inheritance is re-applied on a copy or a
cross-volume move) is correct, and it was still only an argument. It is now a `#[cfg(windows)]` test
and a probe run. **The read-back moved anyway**, to after the rename, because the old code verified
`local-api.json.new` — a path that does not exist by the time the verdict reaches the caller. On
Unix that verdict was true of the final file by an argument the code never made. That is the same
class of defect one level down, inside the file written to avoid it.

**The directory-before-file ordering is a real property, and it needed a second half.**
`restrict_directory(parent)` runs before the temporary is created, so the temporary inherits a
protected list and the token's bytes never touch disk under the loose one. Measured: a file created
inside a protected directory does inherit exactly the three trustees — but *not* `SE_DACL_PROTECTED`,
so it reports `StillInheriting` and would follow the directory if the directory changed. Hence the
file is still restricted in its own right. And `fs::write` alone put the token's bytes on disk before
anything narrowed the file, which is a real window on Unix too — a `0700` directory does not stop a
`0644` file inside it. The temporary is now created empty, restricted, and only then written into.

**The directory's verdict gates the file's.** A perfectly restricted file inside a directory another
user may delete children of is not a restricted file: it can be deleted and replaced, and the CLI
and MCP client then read an attacker's port and token. For a file whose contents *are* the access
control, that is worse than being readable, not smaller. `file_acl::combine` is the pure function
that says so, and a perfect file in a loose directory reports `DirectoryNotRestricted`.

**Ten states, not four, and the count-not-names call.** The Windows read-back can fail in ways
`Wider { mode }` cannot express — it is Unix-shaped and cannot carry a trustee — and collapsing them
into `Unknown` would report something that was measured as something that was not. So five mismatch
arms, each with its own sentence in `labels.ts`. `ExtraTrustees` carries a **count**, not names: the
value crosses to TypeScript and onto a screen that ends up in screenshots and bug reports, and a
trustee name is one of the machine's account and group names. The SIDs go to a `tracing::warn!`
inside `verify` instead, and the label says where to look. `DaclFacts.dacl` is an `Option` because a
NULL access list grants everyone everything while an empty one grants nobody anything, and code that
conflates them reports the worst case as the best.

**`is_confirmed()`'s line is checked versus unchecked, not strict versus lax.** The old doc comment
argued the other one, and it had to be rewritten rather than extended: `OwnerAndAdministrators` lets
administrators read the file and passes, because the list was read back entry by entry;
`InheritedFromProfile` may well be perfectly restrictive and does not, because nothing looked.
`kw_local_api::Permissions::is_as_expected()` — the helper whose "as restrictive as the platform
allows" is the sentence that misled once and is recorded as a finding in three documents — was
deleted. It had no non-test caller. There are now two `is_confirmed()` definitions, one per side of
the IPC boundary, and two definitions of one line is the shape of the original defect, so
`the_two_confirmed_decisions_cannot_drift_apart` walks every variant and requires them to agree.

**The second false comment.** `kw_sidecar::pid`'s `restrict_file` claimed *"on Windows the file
inherits the user profile's ACL, which already excludes other users"* — the same assertion as the
one in `discovery.rs`, in a different crate, about the same profile directory, equally false. Two
independent comments asserting an unverified fact about the same thing is the argument for one
shared helper rather than two call sites that each get to believe something. The PID record's
verdict is logged rather than reported to the user, and the comment says why: its worst case is a
forged entry `crate::reap`'s command-line check already refuses to act on, so refusing to start a
sidecar over an odd access list would be the worse outcome. A PID is not a secret — it is protected
for **integrity**, and `pid.rs`'s own "a record another user could rewrite is a request to signal a
PID of their choosing" is the sentence worth keeping.

**Two things found and not fixed here, both filed (KNEG-110, KNEG-111); the first has since been
fixed.** The verdict was a **snapshot taken when the API starts** —
`local_api_status` reported what the write measured, and nothing re-read the DACL while the
application ran. During this run a trustee was added to a protected directory by something outside
the application, between the write's read-back and the next `icacls`; the application would not have
noticed until its next start. (That specific ACE was an artifact of the sandboxed harness the
measurement ran under, and did not reproduce when `discovery::write` created the directory itself,
which is what the application does — but the general fact is real.) And **CI never compiles any of
this**: `.github/workflows/ci.yml`'s `contracts` job runs on `ubuntu-latest`, and the
`windows-latest` matrix job is switched off for every trigger but `workflow_dispatch`. The pure
classifier *is* covered there, deliberately — `file_acl::classify` takes plain Rust facts, and the
measured DACL above is a fixture in its test module, so the regression test for a Windows exposure
runs on a Linux box. The three Win32 calls are covered by two `#[cfg(windows)]` tests — the
repository's first — and by `cargo run -p kw-security --example dacl_probe`, which verifies only
when given a path so the real `~/.knegiswhisper` can be re-measured without the default being
destructive.
## 2026-08-31 (KNEG-79) — four clients that heard "no" and said nothing

The four cloud meeting clients each read a provider-reported error frame, logged it with
`tracing::warn!("the provider reported an error")`, and carried on. None of `connect`, `send_audio`
or `finish` ever returned an `Err` because of it, so a provider that rejected the session-config
frame and kept the socket open produced a meeting that "completed successfully" holding an empty
transcript — and an empty transcript becomes `MeetingOutcome::NothingTranscribed`, which is exactly
what a quiet room produces. The gap had been recorded three times, in `BENCH_CHECK.md` item 13,
`BUILD_PLAN.md` and this file's own carry-forward, and fixed none of them.

It stopped being hypothetical on 2026-08-28. Both OpenAI sockets were closed by the server
milliseconds after connecting; the application reported **Recording**, kept the indicator up,
captured microphone and system audio for as long as it was left running, and said nothing. One
`DEBUG nothing is consuming the meeting audio` per second was the only trace.

### What was built

`crates/meeting-core/src/fault.rs`: `SessionFault`, one cell per session shared by both readers and
consulted by both writers, plus `ends_the_session` — a pure, total function answering *does a fault
of this kind mean the session is over?*

The pure split was not optional. There is no socket harness in this repository: no `wiremock`, no
`mockito`, no fake `MeetingTranscriptionProvider`, no `crates/meeting-core/tests/`. Every test in
the four socket modules returned before a socket ever opened, and each module's own header said so.
Anything reachable only through a live socket is untested by construction, which is the same reason
`openai::SessionClock` was pulled out of the socket: *a rule that only runs against a live
sixty-minute call is a rule nobody checks.*

### Three decisions worth the space

**`OnceLock`, not `Mutex`, so first-wins is true by construction.** A cascade of frames after the
real error would bury it, so the first fault has to win. Written as `if held.is_none() { ... }` that
is a convention a later edit can invert; written as `OnceLock::set` it is the type's own behaviour,
and there is no poisoned-lock branch to write around this workspace's `unwrap_used = "deny"`.

First rather than last, because of the one real observation there is. The 2026-08-28 order was:

```text
WARN the provider reported an error       The Realtime Beta API is no longer supported.
WARN the transcription socket was closed  said=... (code 4000)
```

The first line explains the meeting. The second is a number. Last-wins keeps the number.

**One cell per session, not one per socket.** Every client here refuses to open only one socket —
"a session with only the microphone open would transcribe half the meeting and report success" — so
a dead system-audio socket has to end the session even while the microphone socket is healthy. The
two almost always die of the same cause, and the recorded sentence names which capture it came
from, so one true sentence beats the same sentence twice.

That has one sharp edge, and it is the reason `openai_socket::reconnect` swaps in a *new* cell
before rebuilding. `Connection::close` sends a close frame and only then aborts the reader, so the
socket a reconnect retires can still read the server's reply — and a close frame is a
`FaultKind::Reported`. Shared across generations, this fix would have failed every meeting over
sixty minutes at its own reconnect: a new defect introduced by the fix for an old one.

**The non-JSON case, decided rather than left to fall through.** All four `interpret` functions
answered *any* unparseable frame with `Incoming::Failed`, so an HTML error body and a text keepalive
this parser happens not to know were the same thing. Making `Failed` fatal without splitting them
would have killed a working meeting over a keepalive — a new defect of the fix's own making, and
the exact failure mode this change exists to prevent.

So there is a fifth variant, `Incoming::Unreadable { preview }`, in all four rules modules, and the
rule is about *when* it arrives: **an unreadable frame on a socket that has never yet produced a
frame this client could parse ends the session; one that arrives after it has does not.** That
targets the observed hazard — garbage where a session-accepted frame belonged — and cannot kill a
stream that has demonstrably been speaking this client's language. "Understood" means *parsed*, so
`Ready`, a transcript, an error frame and even an event this client does not act on all count; ping
and pong never reach an `interpret` call. The loop supplies one `bool` and `ends_the_session` holds
the rule.

The frame itself is repeated back rather than replaced with "not JSON", through one shared
`fault::preview` — control characters flattened, runs collapsed, capped at 120 characters, because
provider responses are outside the trust boundary and this text reaches both a log field and a
sentence on screen. `<html>502 Bad Gateway</html>` is worth ten diagnostics that say "not JSON", and
the wire most likely to produce one is Corti's, which was invented with no vendor documentation at
all.

### Edited four times rather than extracted

`type Socket`, `type Sink`, `struct Connection`, `Connection::close`, the whole `read` skeleton,
`fn connection`, `pause`/`resume`/`cancel` and the `static FALLBACK` blocks are near-duplicated
across the four socket modules. Unifying them is a real refactor with its own risk and KNEG-89
already tracks it, so what was extracted here is the *decision* — one `SessionFault`, one
`ends_the_session`, one `close_reason`, one `preview`, one `SocketFault::into_error` — and the four
call sites were edited by hand.

Four hand-applied copies of a security-relevant decision is exactly how one gets missed, so
`all_four_cloud_clients_record_a_fault_and_consult_it_at_both_ends` reads the four modules' own
source with `include_str!` — the device `kw_network_policy` already uses for
`forbidden-domains.json` — and fails if any one of them lacks the field, any of the four record
calls, or the two `self.fault.take()` sites. It is a text match and will not catch a client that
consults the cell and ignores the answer; the two behavioural tests now at the bottom of each socket
module do that, one client at a time.

Those two tests per module are the first in those four files to reach past the guard clauses, and
they exist because `send_audio` checks the cell **first** — before `paused`, before the reconnect
clock, before the connection lookup. A test can then record a fault exactly as the reader task would
and ask what `send_audio` and `finish` do about it, with no socket, no key and no network. Placing
the check first is also correct on its own terms: a provider that reported an error and kept the
socket open produces a *successful* send, so nothing about the send can be asked.

The per-socket `Closed` cell in `openai_socket` was **not** folded in. Two cells, two jobs: that one
supplies better words for a send that has already failed, this one decides whether the session is
over. Folding them would have put `ad9dac1`'s hard-won behaviour — the thing that made five GA-API
faults diagnosable — at risk for a tidiness gain.

### `stop()`, which was worse than it looked

`stop()` returned early from three places: the recorder thread having stopped, the thread not
answering, and the pump failing. `Live` had already been `take`n by then, so each of them left the
runtime idle while skipping the whole tail — no `OUTCOME_EVENT`, no `MeetingState::Idle`, no
`meeting_window::set_visible(false)`, no `watch.forget`.

And the screen was then stuck permanently, not briefly: `guard` in `useRefresh.ts` does not
`reload()` when a mutation throws, so the frontend stayed on `finishing`, where
`SettingsMeetings.tsx` renders neither Stop nor Discard and disables Start. No working button, tray
still lit, indicator window still up, until the application was restarted.

Every failure is an outcome now. Three free functions came out of it — `close_recorder`,
`pump_result`, `failed_message` — testable with no `AppHandle`, `Db` or `NetworkPolicy`, which is
the shape `resolve_key_ref` and its neighbours already use in that file.

**The whole-file local pass still runs after a pump failure**, and that is a fix in its own right
rather than a concession: the saved note comes from that pass and only falls back to the cloud
partials, so a provider that dies at second zero costs the live transcript, not the meeting. The old
`?` skipped the pass entirely, which was a pure loss. `keep` takes `live_failure: Option<&str>` and
uses it twice — an empty result becomes `Failed` naming what the provider said instead of
`NothingTranscribed`, and a note that *was* produced says in its own text that the live half failed.

### No fake provider, and what it would take

`pump` has zero test coverage and still does. Introducing the repository's first fake
`MeetingTranscriptionProvider` was considered and declined: `pump` already propagates its `Err`
correctly through `?`, so the fake would have tested a line that was not broken, while the broken
line was in `stop()` — which needs an `AppHandle`, a `Db` and a `NetworkPolicy`, none of which a
fake provider supplies. The free functions cover what actually changed.

Recorded for whoever does want it: the obstacle is `pump`'s `app: AppHandle`, and the better of the
two routes is giving `pump` a small `TranscriptSink` trait — matching what `calendar-core` did with
`TokenSender` and its test-only `PlaintextLoopbackSender` — rather than enabling `tauri`'s `test`
feature, which nothing in this workspace uses.

**This entry predicted KNEG-95 would need that, and it did not.** Corrected here rather than left
standing: the decisions KNEG-95 turned out to need — which state to report, whose session an ending
belongs to, which sentence to use — are all free functions over plain values, the same shape
`pump_result` and `close_recorder` already had. `pump` is still untested and still does not need to
be. What a `TranscriptSink` would buy is a test of `pump` itself, which nothing has yet wanted.

### What stayed KNEG-95's, and was taken later the same day

**A dead provider was still silent mid-meeting when this landed.** The indicator stayed up,
recording continued, and nothing reached the screen until Stop. No new `MeetingState` variant, no
change to whether recording continues, `MeetingRuntime::status()` not consulting
`pump.is_finished()`, and no mid-meeting error event — all deliberate, because the choice between
stopping the recording, falling back immediately, and carrying on while saying so belonged to the
repository owner.

That choice was made on 2026-08-31: **carry on, and say so.** Every one of the four items above is
now done, and the reasoning is in the 2026-08-31 (KNEG-95) entry above — including the two races
that decision turned out to contain, neither of which was visible from here.

### What could not be verified, and is not claimed anywhere

**No key exists on any machine this project has touched for AssemblyAI, Deepgram or Corti.** Three
of the four clients' behaviour against a real provider error is unverified, and the tests added here
verify this application's wiring rather than any provider's behaviour. The argument for the change
is that it is exactly the mechanism that would have surfaced the five OpenAI faults of 2026-08-28 in
one attempt instead of five. That is an argument, not evidence, and the code comments,
`PLATFORM_SUPPORT.md` and `BENCH_CHECK.md` item 13 all say so in those terms.

One risk is written into `ends_the_session`'s doc comment rather than hidden: `FaultKind::Reported`
ends the session on the **first** error frame, and a provider that emits benign `error` frames
routinely would make that too eager. The mitigation, if it ever matters, is one line — give
`Reported` the same "before anything was understood" test `Unreadable` has.

### Found while here, filed rather than widened

`deepgram::transcript`'s `gaps: 0` carried the comment *"Nothing is dropped by this client: the
socket either carries a frame or the send fails and the session ends."* That was untrue for a second
reason, predating all of this: `deepgram_socket`'s reader `return`s on `TranscriptBudget`
exhaustion, so a session past `MAX_TRANSCRIPT_BYTES` or `MAX_TRANSCRIPT_EVENTS` keeps recording and
transcribes nothing further — silently, and uncounted, because `gaps` is hardcoded to zero. Bounding
untrusted provider output is deliberate; not counting what the bound costs is a gap. The comment now
says so and the behaviour is unchanged.

> **Fixed the same day (KNEG-109), and the filing understated it.** The reader no longer returns, so
> the ceiling bounds retention without also ending transcription — and without silently switching
> *this* change off for the rest of the meeting, which is what a dead reader did to `SessionFault`.
> See the KNEG-109 entry at the top of this file.
## 2026-08-31 (KNEG-80) — a path the renderer could invent, and why the capability beat the fusion

`Notes > Upload` had a hole with a very short description and a very long consequence.
`pick_import_file` opened a real OS dialog and returned the chosen path **to the renderer**, which
held it in React state and passed it as a plain string to `media_import_audio`,
`media_import_video` or `import_openwhispr` on a later click. Those three read whatever path they
were called with. Nothing confirmed it was the one the dialog returned.

The half that held is worth stating first, because it is the reason this sat unnoticed:
`apps/desktop/src-tauri/capabilities/default.json` grants exactly `["core:default"]` — no `fs:*`,
no `dialog:*`, no `shell:*`, no `http:*` — so the renderer genuinely has no independent way to
*obtain* a path. Every path it could hold came from a real dialog. But "cannot obtain" and "is
checked" are different claims, and only the first was true. A compromised renderer — which
`docs/SECURITY.md`'s threat model includes, so this is not an invented adversary — could call
`media_import_audio` with any path it liked, and the path becomes argv for a spawned ffmpeg, which
writes `converted.wav`, which is read into memory and handed to
`kw_transcription_core::Executor::transcribe`. With a cloud provider configured, that is an
exfiltration path for any readable file on the machine, reached with one IPC call.

### Why a capability rather than fusing pick and import

`note_export_to_file` already demonstrates the airtight shape: it fuses picking and writing into
one atomic command, so the frontend never sees or supplies a path at all. Copying that shape here
was the obvious first answer and it is the wrong one, for a reason that is about the screen rather
than about security. Export is a single click — choose where, write, done. Import is
pick-then-review-then-confirm: the user picks a file, the screen shows what it picked and what
provider will transcribe it, and *then* they press Import. Fusing would collapse the review step
that the screen exists to provide. A guarantee bought by deleting the interaction it was protecting
is not a good trade.

So the path still crosses the boundary, and what makes it safe is a capability instead:
`commands::DialogGrants`, a `Mutex<VecDeque<PathBuf>>` managed in `lib.rs`, written only by
`pick_import_file` and consulted by all three path-accepting commands before they touch anything.

Three implementation choices, each of which had a plausible alternative that is worse:

- **Session-lifetime, not single-use.** Single-use is the tighter policy and it breaks a flow that
  works today: `NotesUpload.tsx`'s `catch` leaves the picked path in state after a failure, so the
  same file can be retried without re-picking. A grant consumed by the first attempt would turn
  every failed import into a re-pick. There is a test for the two-attempt case specifically, so the
  next person to reach for single-use has to delete an assertion that says why not.
- **Bounded by count, not by time.** A time bound would refuse a file the user really did pick if
  they left the review step open — and they realistically will, because that screen can sit on a
  picked path across an ffmpeg install of tens of megabytes. This is the same argument
  `meeting::Watcher::offered` makes in its doc comment for keying on the provider rather than on a
  timestamp: a time-tuned suppression gets one of its two cases wrong whichever way it is set, and
  identity gets both right. Reusing that reasoning was better than restating it. The bound is 32,
  which the screen (one path at a time) will never approach; it exists so a renderer calling the
  picker in a loop cannot grow the set without limit.
- **Keyed on a canonicalised `PathBuf`, never the string.** `pick_import_file` returns
  `path.display().to_string()`, which is **lossy**. Comparing strings would mean comparing a path
  that had already lost information. Both the insert and the check go through `std::fs::canonicalize`
  — which on Windows returns the verbatim `\\?\C:\...` form, so both sides must canonicalise or a
  canonical path gets compared against a raw one and never matches.

> **Superseded 2026-12-28.** The first two points describe a grant that lasted until the
> application quit. It has since come to hold the chosen file open, which kept a USB stick from
> being ejected. It now ends when the import has succeeded, when another file is chosen in its
> place, or when the page or the window closes, and the bound of 32 is gone. The arguments against
> single-use and against a time limit still hold. The third point had ended before: since 2026-11-12
> the exact string is recorded, and since 2026-11-26 the file it leads to is compared with the one
> that is held open. See the 2026-12-28 entry.

### What the lossy path costs, stated rather than buried

A path whose name does not survive `display()` cannot be imported. That is a real refusal and it is
written into the code as one. It is **not** a regression: `check_importable_file`'s `is_file()`
already failed on that same lossy string today, silently and by accident. The change is that it is
now deliberate and says so. If someone with a filename that does this ever reports it, the answer
is to stop round-tripping the path through the renderer at all — i.e. the fusion above, for that
one case — not to compare strings.

One smaller decision inside `authorise`: a path that cannot be canonicalised and a path nobody
granted get the *same* refusal. Distinguishing them would make the command answer "does this file
exist" for any path a compromised renderer cared to name, which is a smaller leak than the one
being closed but is free to avoid — and a path that will not canonicalise cannot be in the set
anyway, since every member of it came out of `canonicalize`.

### The surface is closed, and that was checked rather than assumed

`pick_import_file` is the only dialog-returning command that hands a path to the renderer.
`note_export_to_file` returns one too, but only as an after-the-fact report of what it already
wrote, and nothing accepts it back. Every `#[tauri::command]` in
`apps/desktop/src-tauri/src` was enumerated and its parameters read: exactly three take a path —
`commands::import_openwhispr` (through `ImportRequest.path`), `media::media_import_audio` and
`media::media_import_video`. The other struct-shaped parameters (`NoteUpdateRequest`,
`CleanupSettings`, `EnterpriseConfig`, `Lists`) carry no path field; `CleanupSettings.self_hosted_url`
is a URL and goes through the network policy, not the filesystem.

### What this does not prove

Four unit tests assert the policy — an ungranted path is refused, a granted one survives two
imports, the oldest is evicted past the bound, and an ungranted credential-file path is refused
rather than read (including one reached by traversal that canonicalises onto it). `authorise` takes
no `AppHandle` precisely so those tests can exist; there is no Tauri command test harness in this
repo, so anything reachable only through a command is untested by construction. **Only a real call
against the running application proves the policy is consulted on this path**, and that has not
been run. It is item 1 under Task 12 in `BENCH_CHECK.md`, where it was already written before this
change and where it stays.

Dev mode was checked, not assumed: all four commands are stubbed in `devFixtures.ts`, which
intercepts at `invoke` and throws loudly on anything unstubbed, so no fixture reaches Rust and none
needs a fake grant.

Two doc corrections came along with it. `config/ui-surfaces.json`'s `Notes > Upload` note still
described "Audio, video and URL import" months after URL import was withdrawn — the parity gate
checks `surfaceId`, `component`, `built` and the `data-surface` marker, never the note prose, so
nothing was ever going to catch that. And the same entry said nothing about path restriction. Both
fixed.

---

## 2026-08-31 (KNEG-45) — 39 GGUFs get a digest, and a second standard gets a name

The GGUFs were the last download path with no digest. Closing that was declined twice on the same
grounds — 202 GB of downloading is not justified for a pin — and what changed is not the willingness
to spend it. It is that the pin was available for 36 HTTP requests.

### The lead, and what it took to believe it

The whisper-pins run on the same day found that
`https://huggingface.co/api/models/{repo}/tree/main?expand=true` returns `lfs.oid` per object, and
that this **is** the file's SHA-256 — git-lfs is content-addressed on exactly that hash, so the
pointer file committed in the repository is the digest. It agreed with all six measured whisper
digests. `ggml-large-v3.bin`'s row was read from the API while its 2.9 GB download was still in
flight and predicted the answer correctly.

That was one repository. The issue said so, in as many words: *"Nobody has compared an `lfs.oid`
from a bartowski GGUF repo against a real download."* So the first thing done here was not to write
code.

**36 tree calls covered all 39 objects.** Every one returned a well-formed 64-hex `lfs.oid`, and
every one's `lfs.size` matched the byte count already committed from `x-linked-size`. That second
agreement is worth naming precisely: it is one Hugging Face instrument confirming another, not an
independent measurement, because both are the same publisher's metadata.

**Then the smallest object from each of the seven publishing organisations was downloaded in full
and hashed** — bartowski, Qwen, mradermacher, ggml-org, google, unsloth, LiquidAI, 23.6 GiB — by
`tools/model-pin/pin.mjs`, hashing each stream on its way to disk and taking the length from `stat`.
All seven digests and all seven lengths matched the stated ones exactly. With whisper's six that is
**thirteen objects across eight organisations, 30.08 GiB, no disagreement.**

Those seven are not thrown away afterwards. They are committed as `sha256Measured: true`, which
makes the table honest about itself rather than uniform.

### The distinction, and where it is enforced

`LOCAL_LLM_SIZES` became `LOCAL_LLM_PINS` and every row now carries a digest. Seven carry a flag
saying this project hashed it.

**What a stated oid buys.** An exact length turns "roughly this file" into "a file of exactly
6,169,341,984 bytes", which was `KNEG-101` and was a real narrowing. It is still satisfied by *any*
6,169,341,984 bytes. A digest is satisfied by one file. Corrupted transfer, truncation that
happened to keep the length, accidental re-upload: all three now fail where they used to install.

**What it does not buy, and this is the sentence the implementation had to keep.** The oid comes
from the same host as the bytes. A compromised huggingface.co would serve both halves of the
comparison, and a digest committed to *this* repository is what defends against that. So the two
are not the same claim and must not be reported as one.

Three places enforce that, rather than one comment asking nicely:

- **The type.** `DigestCheck` has `Measured(String)` and `Stated(String)`, so nothing downstream can
  reach the digest without having been handed which kind it is. A `String` and a `bool` beside it
  would have let a caller read one and forget the other.
- **The wire.** `local_model::VerifiedBy` gained a fourth variant, `StatedDigest`, spelled
  `"stated-digest"`. The enum's own comment already predicted this: it exists because the frontend
  used to re-declare a `&'static str`'s values by hand, so *"a fourth state added here would have
  reached a UI that did not know about it"*. It duly arrived.
- **The screen.** *checksum verified* and *checksum verified against the publisher's own* are
  different rows in `verificationLabel`, and the row says it **before** the Install button as well
  as after, for the reason the size is said before it.

### On overturning a prohibition

The comment being replaced said, in bold: *"do not add a `sha256` here on the strength of it. A
digest belongs to bytes somebody actually hashed."* Written by the same run that measured the
whisper pins, and it was right about what it was aimed at — the only alternative then on offer was
deriving a digest from one download, which pins whatever arrived while looking like a guarantee. It
still forbids that.

An oid is a different object. It is stated by the publisher *before* any transfer, which is what
makes it testable against one, and thirteen downloads is what testing it looked like. The rewritten
comment carries the old prohibition verbatim and says why this is not an instance of it, because a
rule that quietly disappears when it becomes inconvenient teaches the next reader nothing.

### The check costs a full read of the file

Verification is a second pass: `kw_sidecar::integrity::hash_file` reads the finished download back
off the disk. For `qwen3-32b-q4_k_m` that is 19.8 GB, so it runs under `spawn_blocking` and emits
its own progress state. `LocalLlmProgress::Verifying` exists because a progress line that stops
moving for a minute reads as a hang, not as work.

Two deliberate limits, recorded rather than implied:

- **Length first, then hash.** The length is free — it is already on the filesystem — and a
  truncated transfer is the common failure, so checking it first turns the common case into a
  specific message rather than a digest mismatch that could mean anything.
- **The hash happens at install and is still not repeated.** The whisper path *does* re-hash on
  every status call, and gets away with it because its largest model is 3 GB; re-reading 20 GB every
  time a settings screen opens is not a trade worth making. What changed on 2026-09-01 is what the
  screen says afterwards: `installed: true` used to mean only that the path existed, so a model
  corrupted after a successful install was not caught and did not look any different. KNEG-107
  replaced that boolean with a four-state `GgufIntegrity` read from a record written beside the
  file, and added a re-hash a user can ask for. See the dated entry.

### An install is as verified as its weakest half

Five models download a speculative-decoding drafter alongside the GGUF, from a different repository.
`VerifiedBy::weaker` picks the lower of the two verdicts for the `Done` event, so a drafter riding
in on a stated oid cannot be reported under the model's measured one. Its ordering is written as
explicit ranks rather than derived from `PartialOrd`, so reordering the variants for readability
cannot silently reorder the strengths.

`Done`'s `verifiedBy` is `Option`, and `None` means the files were already on disk and this install
checked nothing — which is honest where borrowing the previous install's claim would not be.

### `--verify-stated`, and why it is a second verb

`tools/model-pin/pin.mjs --verify` downloads and re-hashes. It cannot cover these 39 objects for the
reason they went unpinned for so long. `--verify-stated` re-reads the trees instead: 36 requests, no
bodies, a few seconds, and it fails if any digest or length has moved. The weekly `pin-verify.yml`
runs it beside the two download-based checks.

Two commands rather than one flag, because a tool that prints "verified" must never be vague about
which of those it did. Its success line says how many of the objects it checked are pinned to bytes
hashed here — the ones it is *not* the right instrument for.

For the thirty-two stated pins this is the same standard they were taken at, so agreement means
"unchanged". For the seven measured ones it is strictly weaker, and the test's doc comment says so:
agreement means Hugging Face has not re-uploaded, not that the bytes are still what we hashed. Only
a download proves the second thing.

### Two counts are asserted rather than assumed

`every_local_model_carries_a_digest_the_installer_will_check` asserts 39 objects, zero with no
digest, and **exactly seven** measured. The last of those is not a lower bound on purpose. If it
moves, either somebody measured more — good, and the number should follow in the same commit — or a
pin was quietly downgraded, which is the thing worth catching. The same shape asserts 39 in
`pin.test.mjs`, so a pin dropped from `LOCAL_LLM_PINS` cannot make `--verify-stated` check 38
objects and pass.

---

## 2026-08-31 (KNEG-100/102) — a ceiling that lied, four unbounded downloads, and 21 measured archives

`f17a5fd` added two real protections and left them almost unused.
`NetworkPolicy::download_to_file_bounded` refuses a body larger than a pinned length before it
reaches disk; `kw_sidecar::extract_with_limit` caps what an archive may write when it is unpacked.
One caller used either. This pass made both of them true everywhere they belong, and found that
the extraction half had never worked for four of its five archive kinds.

### The ceiling applied to one archive kind in five (KNEG-102)

`extract_with_limit`'s doc comment said "refusing to write more than `max_bytes` in total". Its
body threaded `max_bytes` to `TarBz2` alone; `Zip`, `TarGz`, `TarXz` and `Bare` took the argument
and discarded it. **A ceiling that lies is worse than no ceiling** — it is the difference between a
caller knowing it is unprotected and a caller believing it is protected. Nothing was exposed by
it, because the only caller passing a limit installs `.tar.bz2` models. Luck, not design, and the
luck would have run out at the next commit, which threads limits through the sidecar path — `zip`
on Windows, `tar.xz` on Linux.

**The header rule is not enough, and this was read rather than assumed.** The `TarBz2` path
accumulated `entry.size()` and refused before writing. That is exact for a tar: `tar::Entry`'s
reader is an `io::Take` over the same header size (`tar-0.4.46/src/entry.rs`, `EntryIo::Data`), so
the bytes cannot disagree with the header. A zip entry's reader is a decompressor over
`take(compressed_size)` (`zip-2.4.2/src/read.rs`, `make_reader`), and nothing in it holds the
inflated output to the `uncompressed_size` the central directory declares.
`a_zip_whose_header_understates_its_output_is_refused_on_the_real_bytes` patches a one-entry zip's
declared size down to 1 for a 1 MiB payload; the crate hands over all 1 MiB. A header-only ceiling
would have passed it, which is precisely the decompression bomb the ceiling exists for. So the
copy is now bounded on the bytes that arrive as well, with the declared-size check kept in front of
it as the fast refusal that stops an oversized entry landing at all.

**A refusal takes back what it wrote.** `extract_tar_limited` returned `Err` and left every file it
had already written; so did `extract_tar` and `extract_zip` on a corrupt entry or an unsafe name. A
half-unpacked directory can look convincing to a later `locate`. The rollback removes its own files
and then its own directories, deepest first, with `remove_dir` rather than `remove_dir_all` — and
never `dest`, because for `sherpa_models::install` `dest` is the models *root* and clearing it would
take every other installed model.

**`InstallError::ExtractedTooLarge`** replaces `Archive { detail: "extracted data exceeds …" }`.
`tests/tar_bz2_fixture.rs` had asserted on that substring because there was nothing better to match
on.

One test per `ArchiveKind`, every one overflowing on a *later* entry. The only ceiling test that
existed used `max_bytes = 1`, which trips on the first entry and so proves nothing about partial
output. Both sides of the boundary are asserted: an extraction fitting its ceiling exactly succeeds
for all four archive kinds, because a bound that refuses a legitimate install is worse than no
bound.

### The extracted footprint of all 21 published sidecar targets, measured

`Asset` had `sha256` and `sizeBytes` and no analogue of the `maxExtractedSizeBytes` the sherpa
models carry, so there were two options: add the field and measure 21 targets, or bound the
download only and say the extraction ceiling for sidecars is deliberately absent. The measurement
turned out cheap — 1.85 GB in total, and `tools/sidecar-pin/pin.mjs` already downloads and indexes
every archive on `--verify` — so the field exists and is mandatory.

`node tools/sidecar-pin/pin.mjs --extracted --write`, 2026-08-31. Download and extracted are
measurements; ceiling is the judgement.

| target | archive | download | extracted | ceiling |
| --- | --- | --- | --- | --- |
| whisper/windows-x86_64 | zip | 8,361,840 | 21,213,696 | 27,262,976 |
| whisper/linux-x86_64 | tar-gz | 9,503,425 | 24,527,510 | 31,457,280 |
| whisper/linux-aarch64 | tar-gz | 4,572,294 | 10,587,134 | 13,631,488 |
| llama/windows-x86_64 | zip | 17,287,711 | 44,587,872 | 56,623,104 |
| llama/linux-x86_64 | tar-gz | 15,646,315 | 39,784,422 | 50,331,648 |
| llama/linux-aarch64 | tar-gz | 12,665,261 | 31,133,878 | 39,845,888 |
| llama/macos-x86_64 | tar-gz | 11,280,969 | 27,561,662 | 34,603,008 |
| llama/macos-aarch64 | tar-gz | 10,978,734 | 27,450,446 | 34,603,008 |
| ffmpeg/windows-x86_64 | zip | 145,349,121 | 343,922,176 | 429,916,160 |
| ffmpeg/linux-x86_64 | tar-xz | 111,679,252 | 348,784,736 | 436,207,616 |
| ffmpeg/linux-aarch64 | tar-xz | 96,564,568 | 283,579,184 | 355,467,264 |
| yt-dlp/windows-x86_64 | bare | 17,840,399 | 17,840,399 | 17,840,399 |
| yt-dlp/linux-x86_64 | bare | 40,446,224 | 40,446,224 | 40,446,224 |
| yt-dlp/linux-aarch64 | bare | 40,167,448 | 40,167,448 | 40,167,448 |
| yt-dlp/macos-x86_64 | bare | 37,146,048 | 37,146,048 | 37,146,048 |
| yt-dlp/macos-aarch64 | bare | 37,146,048 | 37,146,048 | 37,146,048 |
| sherpa/windows-x86_64 | tar-bz2 | 24,378,225 | 43,812,352 | 55,574,528 |
| sherpa/linux-x86_64 | tar-bz2 | 384,752,102 | 1,249,715,232 | 1,562,378,240 |
| sherpa/linux-aarch64 | tar-bz2 | 337,820,882 | 920,336,696 | 1,151,336,448 |
| sherpa/macos-x86_64 | tar-bz2 | 254,918,578 | 879,667,336 | 1,099,956,224 |
| sherpa/macos-aarch64 | tar-bz2 | 231,438,974 | 777,705,592 | 973,078,528 |

Four things this measurement decided rather than assumed:

- **Extracted is not the archive's uncompressed size.** Only the entries inside the payload
  directory are ever written — the Windows whisper archive carries `main.exe`, `SDL2.dll`,
  `llama.dll` and a dozen test binaries that are not — so `extractedBytes` mirrors
  `install::payload_relative` rather than summing the index.
- **For zip, the entries are inflated rather than read off the central directory.** Same reason the
  Rust now bounds on real bytes: `uncompressed_size` is a declaration. The tool decompresses each
  payload entry with `inflateRawSync` and counts what comes out.
- **The ceiling is one stated rule, not 21 numbers.** Measured + 25%, rounded up to the next MiB
  (`withHeadroom`). The drift a pinned asset sees between upstream builds is a few percent — a
  rebuilt binary, an added microarchitecture DLL — not a multiple, and 25% absorbs that while still
  refusing something that decompresses to several times what was measured. It errs high because
  being wrong high costs protection and being wrong low refuses a legitimate install, which is the
  trade `SHERPA_PINS` already records for its two hand-chosen figures.
- **`Bare`'s ceiling is its download size, with no headroom.** The file is copied verbatim, so
  headroom above a digest-pinned length could only ever be reached by a different file.

**All 21 digests were re-verified in the same run**, as a side effect worth stating: the tool
refuses to measure an asset whose digest has moved, because a ceiling derived from unpinned bytes
pins the wrong number. `--verify` now re-measures the extracted total too and fails when a
committed ceiling has become too tight to install through — the failure mode
`docs/PLATFORM_SUPPORT.md` records for the sherpa `sizeMb` figure, caught by CI rather than by a
user.

### Which downloads got bounded, and which deliberately did not

| caller | download | extraction |
| --- | --- | --- |
| `sidecar::install` — all 21 targets | `sizeBytes`, exact | `maxExtractedSizeBytes` |
| `sherpa_models::install` | already bounded | already limited |
| `models::install` — whisper `.bin` | `expectedSizeBytes` where `Integrity::Pinned` | n/a |
| `local_llm::download_gguf` | `sizeBytes` where `SizeCheck::Exact` | n/a |
| `examples/sherpa_probe.rs` | `expectedSizeBytes` | `maxExtractedSizeBytes` |

**A bound is only ever an exact figure**, and that is the whole reason two of those rows are
conditional. A bound refuses a transfer mid-flight, so a *declared* length cannot be one: the true
length may be on either side of it. Bounding `SizeCheck::Approximate` would have reintroduced
KNEG-101 in a faster form — eighteen GGUFs were declared 6.7–7.9% larger than the file Hugging Face
serves, and the version of `download_gguf` that compared the *finished* download against that
figure deleted all eighteen after 101 GB of successful transfer. A bound would have refused them
sooner and just as wrongly. So `Approximate` and `Integrity::Size` keep their tolerance as a
post-download check and never become bounds, which leaves an unmeasured model degraded rather than
broken. Every shipped model reaches the bounded arm today.

### The partial-file leak, and the first test for `DownloadTooLarge`

`download_to_file_bounded`'s streaming refusal returned after creating and partially filling the
file, with no `remove_file`. So did the mid-stream write error and the chunk error from a dropped
connection — three returns, no cleanup, and a truncated body left on disk that a later
`is_installed` check finds as convincing as a refused one. The body half is now
`stream_to_file`, so every failure leaves through one cleanup path in the caller.

**`PolicyError::DownloadTooLarge` had no test anywhere.** It was written, shipped, used by one
caller and never exercised. There are four now, against a minimal loopback HTTP server in the test
module (extending the `respond_once` helper `get_text` already used, rather than adding a mock
harness). They cover something the one-line doc comment had not recorded: **the `content-length`
pre-check often does not run at all.** It uses `Option::zip`, so a response with no
`content-length` — a chunked one, or HTTP/1.0 with `Connection: close` — skips it entirely, and the
running total in the streaming loop is the check that actually guarantees the bound. That is
correct behaviour, since a header is a claim and a body may be longer than its own header says, but
it was undocumented. The tests exercise both shapes, plus a body exactly on its limit (the normal
case, since every real bound is an exact pinned length) and an unbounded download of any length.

### Verified against the real network

- `cargo test -p kw-sidecar --test real_install -- --ignored` — the pinned whisper sidecar
  downloads, verifies and unpacks under both new bounds.
- `cargo test -p kw-transcription-core --test local_dictation -- --ignored` — a real whisper model
  under the exact-size download bound.
- `cargo test -p kw-transcription-core --test subtitle_export -- --ignored` — a sidecar *and* a
  model, so both new bounds in one run.

None of them refused a legitimate install, which was the risk worth checking: a bound that refuses
one is worse than no bound.

### Filed, not fixed

**KNEG-106** (Low). `extract_tar_xz` decompressed the whole tar into a `Vec<u8>` before looking at
an entry, because `lzma-rs` decompresses into a `Write` and exposes no streaming `Read`.
`max_bytes` bounds what reaches `dest` and could not bound that buffer, so a `.tar.xz` was a memory
bomb whatever ceiling was passed — independent of the output ceiling it now honours. Behind a
mandatory digest, and the only pinned `tar-xz` assets are ffmpeg on Linux at ~100 MB compressed and
~300 MB extracted. **Fixed the same day**: a bounded channel between the decompressor and the tar
reader. See the KNEG-106 entry above — the interesting part is that the first test for the bound
passed against a sixty-four-gigabyte queue.

---

## 2026-08-31 (whisper pins) — six digests measured, and three pin tables become one

`crates/transcription-core/src/models.rs` had carried, since it was written, a `PINNED` table with
one row in it and a paragraph explaining why: pinning the other five whisper models "means
downloading roughly seven gigabytes once, which is a job for a tool rather than something to invent
digests for here". `tools/model-pin/pin.mjs` (`11f0846`) is that tool. It downloaded all six.

### What was measured

Every model fetched in full from its registry `downloadUrl` on 2026-08-31, hashed as the stream
passed through to a file, and its length taken from `stat` afterwards — never from
`content-length`, because a truncated body agrees with its own header. 6,966,596,962 bytes in one
run — 6.49 GiB, 14 min 33 s of transfer on this connection.

| model | file | SHA-256 | bytes | baseline declared |
| --- | --- | --- | --- | --- |
| `tiny` | `ggml-tiny.bin` | `be07e048…c6e1b21` | 77,691,713 | 78,000,000 |
| `base` | `ggml-base.bin` | `60ed5bc3…ba2efe` | 147,951,465 | 148,000,000 |
| `small` | `ggml-small.bin` | `1be3a9b2…ea987b` | 487,601,967 | 488,000,000 |
| `medium` | `ggml-medium.bin` | `6c14d5ad…156208` | 1,533,763,059 | 1,570,000,000 |
| `turbo` | `ggml-large-v3-turbo.bin` | `1fc70f77…e2bc69` | 1,624,555,275 | 1,670,000,000 |
| `large` | `ggml-large-v3.bin` | `64d182b4…94d1e2` | 3,095,033,483 | 3,140,000,000 |

**`tiny` is the control, and it reproduced.** `be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21`
and 77,691,713 bytes, identical to what `models.rs` had committed — a different day, a different
tool, the same answer. That validates the measurement of the other five in the same run as it
re-validates the one pin that already existed.

The declared column is the shape of the whole baseline: every figure is a round million or ten
million, and every one of the six is **high**, by 0.033% to 2.797% — `base` by 48,535 bytes and
`turbo` by 45,444,725. None of them is a measurement of anything, and the errors do not follow a
constant, so they are not the unit-confusion bug `98e836b` found in the GGUF sizes. They are
somebody rounding up.

### An unpredicted finding: Hugging Face states the SHA-256, and it is right

`https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main?expand=true` returns, per LFS
object, `lfs.oid` — which *is* the file's SHA-256, because that is what git-lfs keys on. It agreed
with all six measured digests and all six measured lengths, on the nose. `large`'s row was read
from that API while its 2.9 GB download was still in flight and predicted
`64d182b4…94d1e2` / 3,095,033,483 correctly.

That matters for **KNEG-45**, now re-scoped to only the 35 local-LLM GGUFs, declined on the
grounds that 202 GB of downloading is not justified for a pin. There is a third option between
"size only" and "bytes we hashed": pin the publisher's stated `lfs.oid`. The cost is **one API call
per repository**, not per object — `tree/main` lists every file in the repo with its oid and size in
one response — so the whole 39-object table would be a handful of requests rather than 202 GB.
Six-for-six agreement over 6.9 GB is real evidence that the metadata is accurate.

**It is a weaker standard and the distinction has to survive.** The oid is a claim by
huggingface.co, delivered over the same channel as the bytes. It defends against a corrupted
transfer and against an accidental re-upload; it does not defend against a compromised
huggingface.co, because one host would serve both halves. A digest measured once and committed to
*this* repository does defend against that, which is the whole reason `config/sidecars.json`'s rule
is "a pin is only a pin if it was measured". So: a middle tier, strictly better than a length,
strictly worse than the strong pin, and it must never be written into a table that reads as the
strong pin.

**Recorded as a lead on KNEG-45 rather than done here — and taken up later the same day.** The lead
held: see the KNEG-45 entry above, where seven objects across seven publishing organisations were
downloaded and hashed to test it before any of it was written down as a pin.

### Three pin tables became one

The pins are `WHISPER_PINS` in `tools/integration-audit/generate-provider-registry.mjs`, beside
`SHERPA_PINS` and `LOCAL_LLM_SIZES` — **not** an extended `PINNED` array in Rust, which is the
architecture call worth recording. The argument is not tidiness. Three model families keeping their
pins in three different places had already produced a concrete absurdity: `model-pin --verify` had
to **parse Rust from Node** to check the whisper half, with a regex over
`const PINNED: [(&str, &str, u64); N]` and the array's declared arity as a checksum on the parse.
That reader worked. It should never have needed to exist.

`models.rs` now reads `sha256` and `expected_size_bytes` off
`kw_provider_registry::WhisperModel`, the generator emits both, and `--verify` reads one generated
JSON document for all eight pins. `parseWhisperPins` and its five tests are deleted. They were
written as a deliberate tripwire for exactly this migration and they fired once, which is what a
tripwire is for — retiring them is the outcome, not a loss of coverage.

### `expectedSizeBytes` is the measured length now, and one claim was false

The registry's `expectedSizeBytes` for whisper is overridden with the measured figure rather than a
tolerance being kept around the rounded one. That was free, and the reason `models.rs` gave for not
doing it was wrong:

> A tolerance rather than a rewrite of the registry, because the rounded figures are also what the
> settings screen shows.

**They are not.** `apps/desktop/src/views/SettingsTranscription.tsx` formats `sizeMb` — `142 MB`,
`466 MB` — and never reads `expectedSizeBytes` at all. The field has exactly one consumer in the
repository, `models::integrity_for`. `sizeMb` stays rounded, because it is a display estimate and
showing a user 77,691,713 helps nobody. The false sentence is corrected where it was written.

### What is kept although nothing reaches it

`Integrity::Size`, `Verification::SizeOnly`, `SIZE_TOLERANCE` and `within_tolerance` all survive
with no shipped model reaching them, and each says so where it is defined so nobody removes it as
dead code. The reason is the same one `98e836b` gave for keeping `SizeCheck::Approximate`: a model
added to the baseline before somebody spends the bandwidth to hash it — 2.9 GB, for a model the
size of `large` — should be **degraded, not broken**.
A tolerance is the right answer to a rounded number and the wrong answer to a measured one, and the
unmeasured model is the only case that still has a rounded number.

`within_tolerance`'s last consumer outside this module is `SizeCheck::Approximate` in
`apps/desktop/src-tauri/src/local_llm.rs`; that is named in the doc comment, because "who still
calls this" is the question a future reader will actually have.

Note the asymmetry with sherpa, which is deliberate: an unpinned sherpa model cannot be installed
at all (`MissingPin`), an unpinned whisper model degrades to a size check. A sherpa model is an
archive that gets extracted; a whisper model is one file from a repository whose five siblings were
hashed.

### What this costs, and it is the same cost twice

All six URLs are `resolve/main` — a branch pointer, not a revision. Until today a re-upload had to
move a file by more than 5% to be noticed; now any change at all fails the install with an
integrity error and the user cannot proceed. Identical to the trade `98e836b` took for the GGUF
sizes, taken again for the same reason: a silent pass means running weights nobody here measured.
See **KNEG-103**, which now covers a digest-exact surface rather than a size-exact one.

> **Superseded the same day.** KNEG-103 landed: all six URLs name commit `5359861c` instead of
> `main`, so this cost is no longer paid — a publisher pushing cannot move the bytes these digests
> describe. The entry above is what was true when the digests were measured, and the reasoning that
> made pinning the revision the obvious next thing. See the KNEG-103 entry at the top of this file.

What notices first is `node tools/model-pin/pin.mjs --verify`, and its weekly cost went from about
1 GB to about **8 GB** — two Parakeet archives plus six whisper models rather than one.
`.github/workflows/pin-verify.yml` carries the new figure and the `--only` escape hatch if the
runtime ever becomes the problem.

### Verified, and not

**Verified:** all six digests reproduced by a full download; `tiny` reproduced its previously
committed pin; a registry invariant test asserts every whisper model resolves to `Integrity::Pinned`
(mirroring `every_installable_sherpa_model_has_integrity_and_size_limits`); `cargo test -p
kw-transcription-core --test local_dictation -- --ignored` drives the real round trip — download,
`Verification::DigestMatched`, server start, correct transcript — through the shipped `install` path
now that it reads the registry instead of a table in its own file.

**Not verified:** nobody has installed any of the five newly pinned models through the application.
`BENCH_CHECK.md` carries that as a by-hand item and **KNEG-105** as an issue, with `base` named
because it is the recommended model and the one a new user presses first. The two
Parakeet digests were also re-measured today by full download (464.6 MiB and 478.1 MiB) and both
matched; that upgrades `SHERPA_PINS`' comment from "the byte counts agree with `content-length`" to
"both digests and both lengths came off the disk", and its comment now says what that does and does
not prove.

---

## 2026-08-31 (local-LLM sizes) — eighteen models nobody could install, and 2^30 ÷ 10^9

`download_gguf` deletes a finished download whose length is more than 5% from the size the registry
declares. Eighteen of the thirty-five local text-generation models were declared 6.7–7.9% larger
than the file Hugging Face actually serves, so **all eighteen downloaded in full, failed the check,
and were deleted** — 101 GB of successful transfer, thrown away on arrival, `Qwen3 32B` and
`GPT-OSS 20B` among them. There was no way to install any of them, and nothing in the failure said
so: the message blamed the download for being the wrong length, which reads like a bad connection
and invites a retry that fails identically.

### Where the numbers came from, measured

Every model and every speculative-decoding drafter — 39 objects, 202 GB — was HEADed at
`https://huggingface.co/{hfRepo}/resolve/main/{fileName}` on 2026-08-31 and its `x-linked-size`
read. Hugging Face serves these through LFS: a `resolve/main` request answers **302**, so
`content-length` describes the redirect and `x-linked-size` carries the object. Four were
cross-checked against `/api/models/{hfRepo}/tree/main`, which reports the same `lfs.size`. The
whole set was then re-measured a second time through the shipped code path — `NetworkPolicy` under
`UserTriggeredModelDownload` — and agreed on all 39.

Pass and fail below are recomputed with `within_tolerance`'s own arithmetic, which divides by
`expected`, not by `actual`. That matters: it is the difference between reporting what is wrong and
reporting what the shipped code rejects.

### The root cause is a base-2 conversion of a base-10 label

Upstream's baseline carries a human `size` label per model — `"5.0GB"`, `"2.5GB"` — and its
`sizeBytes` was produced from that label by multiplying by **2^30 instead of 10^9**.

| model | declared | measured | declared ÷ measured | declared ÷ 2^30 | measured ÷ 10^9 |
| --- | --- | --- | --- | --- | --- |
| `qwen3-8b-q4_k_m` | 5 402 263 552 | 5 027 783 488 | 1.074482 | 5.0313 | 5.0278 |
| `qwen3-8b-q5_k_m` | 6 281 625 600 | 5 851 112 224 | 1.073578 | 5.8502 | 5.8511 |
| `qwen3-4b-q4_k_m` | 2 684 354 560 | 2 497 280 256 | 1.074911 | 2.5000 | 2.4973 |
| `qwen3-1.7b-q8_0` | 1 965 555 712 | 1 834 426 016 | 1.071483 | 1.8306 | 1.8344 |
| `qwen3-32b-q4_k_m` | 21 260 251 955 | 19 762 149 024 | 1.075807 | 19.8002 | 19.7621 |
| `qwen2.5-1.5b-instruct-q5_k_m` | 1 395 864 371 | 1 285 494 304 | 1.085858 | 1.3000 | 1.2855 |
| `qwen2.5-3b-instruct-q5_k_m` | 2 620 055 552 | 2 438 740 384 | 1.074348 | 2.4401 | 2.4387 |
| `qwen2.5-7b-instruct-q4_k_m` | 5 025 128 858 | 4 683 074 240 | 1.073041 | 4.6800 | 4.6831 |
| `qwen2.5-7b-instruct-q5_k_m` | 5 841 530 470 | 5 444 831 936 | 1.072858 | 5.4403 | 5.4448 |
| `mistral-nemo-12b-instruct-q4_k_m` | 8 028 321 792 | 7 477 208 320 | 1.073706 | 7.4770 | 7.4772 |
| `mistral-7b-instruct-v0.3-q4_k_m` | 4 692 635 648 | 4 372 812 000 | 1.073139 | 4.3704 | 4.3728 |
| `mistral-7b-instruct-v0.3-q5_k_m` | 5 519 900 672 | 5 136 175 328 | 1.074710 | 5.1408 | 5.1362 |
| `llama-3.2-3b-instruct-q4_k_m` | 2 168 958 976 | 2 019 377 696 | 1.074073 | 2.0200 | 2.0194 |
| `llama-3.1-8b-instruct-q4_k_m` | 5 282 717 696 | 4 920 739 232 | 1.073562 | 4.9199 | 4.9207 |
| `gpt-oss-20b-mxfp4` | 12 999 763 968 | 12 109 566 624 | 1.073512 | 12.1070 | 12.1096 |
| `gemma-4-e4b-it-q4_k_m` | 5 812 137 984 | 5 405 170 144 | 1.075292 | 5.4130 | 5.4052 |
| `gemma-4-e2b-it-q4_k_m` | 3 711 514 624 | 3 462 680 032 | 1.071862 | 3.4566 | 3.4627 |
| `gemma-3-12b-it-q4_k_m` | 7 847 624 704 | 7 300 575 264 | 1.074932 | 7.3087 | 7.3006 |

**2^30 ÷ 10^9 = 1.073741824.** Over the eighteen, declared ÷ measured has mean **1.074509**. Drop
the single outlier and the seventeen remaining average **1.073841**, none of them more than
**0.210%** from the constant. Read the last two columns as one claim: *declared ÷ 2^30* recovers the
model's size **in base-10 GB**, to three or four significant figures, in every row.

Two rows are the label itself, unrounded:

- `qwen3-4b-q4_k_m` — label `"2.5GB"`, declared `2 684 354 560` = **2.5 × 2^30**, exactly.
- `qwen2.5-1.5b-instruct-q5_k_m` — label `"1.3GB"`, declared `1 395 864 371` = **1.3 × 2^30**,
  exactly. This is the outlier at 7.907%, and it is worse than the rest for a second reason on top
  of the first: the file is 1.2855 GB, so the two-significant-figure label was already 1.1% high
  before anything multiplied it. Label rounding and unit confusion compound.

The other sixteen are finer-grained than their own two-digit label — `qwen3-8b-q4_k_m` declares
5.0313 GiB against a `"5.0GB"` label — so whatever the conversion consumed was a more precise GB
figure than the label the baseline kept. The residual ±0.2% is not explained; the 7.4% is, and the
7.4% is the whole defect.

### Three things the measurement found that the theory did not predict

**1. `llama-3.2-1b-instruct-q4_k_m` is the same bug one unit down, and it passes.** Declared
`847 249 408` = **808 × 2^20**, exactly; the file is `807 694 464` bytes = 807.69 MB, which rounds
to the 808 **MB** that was then read as MiB. Its ratio is 1.048973 against 2^20 ÷ 10^6 =
**1.048576**. It survives only because the mebibyte error is 4.86% and the gibibyte error is 7.37%,
and the tolerance is 5%. One model was saved by its own smallness.

**2. The three `qwen3.5-*` models are not this bug at all, and one of them passes by 5.6 KB.** Their
declared sizes are *smaller* than the real files (95.2–95.5% of them) and are not round in any base
— `5 889 811 552` for a 6 169 341 984-byte file. Each bartowski repo has a single upload
(2026-05-19, checked through `/api/models/…/commits/main`), so these are not stale figures from a
re-upload; where they came from is unknown. What matters is the margin:

| model | difference ÷ expected | margin below the 5% tolerance |
| --- | --- | --- |
| `qwen3.5-2b-q4_k_m` | **4.9958%** | 0.0042 pp — about 5.6 KB |
| `qwen3.5-4b-q4_k_m` | 4.9198% | 0.08 pp |
| `qwen3.5-9b-q4_k_m` | 4.7460% | 0.25 pp |

`qwen3.5-9b-q4_k_m` is the **recommended** model, and `qwen3.5-2b-q4_k_m` was four kilobytes of
upstream metadata away from joining the eighteen. The set that worked was not a set that was right;
it was a set that had not yet drifted far enough to fail.

**3. Two models that looked exact were 2 240 bytes short — the same 2 240 in both.**
`gemma-4-31b-it-q4_k_m` and `gemma-4-26b-a4b-it-q4_k_m`, both from bartowski, both declared exactly
2 240 bytes below what is served. That is the re-upload case, live and already present: two files
whose length changed by a GGUF metadata block since somebody measured them. It is the reason the
`#[ignore]`d re-measurement test below is not a formality.

**Eleven** models matched to the byte, and all four drafters — fifteen of the thirty-nine objects.
They are the ones somebody actually measured: all five `lfm2*`, the four Gemma QAT builds with their
drafters, `gemma-3-4b-it` and `gemma-3-1b-it`. Six of the seventeen that *passed* did not match: the
three `qwen3.5-*`, `llama-3.2-1b`, and the two bartowski Gemma 4 builds 2 240 bytes adrift.

### The fix, and where the numbers now live

`LOCAL_LLM_SIZES` in `tools/integration-audit/generate-provider-registry.mjs`, keyed by model id,
carrying `sizeBytes` and `draftSizeBytes` for all 35 models and all 4 drafters. It sits beside
`SHERPA_PINS` and is built on the same reasoning: `config/upstream-integration-baseline.json` is a
frozen record of what upstream had and must not gain fields we invented, and
`config/provider-registry.json` is generated, so a fix hand-edited into it dies at the next
regeneration — which is exactly what happened to the Parakeet digests in `f17a5fd`. A pin naming an
id the baseline does not have is a `die()`, as is a drafter pin on a model with no drafter.

**The pins are measurements, and they are the weaker kind.** `tools/sidecar-pin/pin.mjs` downloads
the asset and records bytes on disk, which is why it can also pin a SHA-256. These are what the
publisher's own object size says over HTTP. The difference is deliberate and it is a cost decision:
202 GB of downloading to confirm a length that Hugging Face already states is not justified for a
size pin. The doc comment says so in those words, so that nobody later reads the table as the
stronger thing and adds a `sha256` next to it. A digest belongs to bytes somebody hashed.

### Exact equality, and what it costs

The registry now carries `sizeMeasured` per model and per drafter, and `download_gguf` reads it
through a three-state `SizeCheck`: `Exact` for a measured size, `Approximate` (the old 5%) for a
declared one, `Unknown` for no size at all.

**Why exactness became safe:** a tolerance is the right answer to a *rounded* number and the wrong
answer to a *measured* one. Against a figure read from the publisher's own object size there is
nothing left to round — the file either has that many bytes or is not that file. The 5% window was
simultaneously wide enough to hide this defect for the seventeen models it passed and too narrow to
install the eighteen it failed, which is what a tolerance around an unmeasured number always is.

**What it costs:** an upstream re-upload now fails the install loudly instead of passing silently.
Taken deliberately — a silent pass means the user runs weights nobody here ever measured — and it
is not a hypothetical cost, because two models had already drifted by 2 240 bytes. What keeps it
survivable is `the_measured_sizes_still_match_hugging_face` in `local_llm.rs`: `#[ignore]`d, 39 HEAD
requests, no bodies, about six seconds, and it re-measures the committed table against the live
files. It passed on all 39 at the time of writing. The `Approximate` arm is kept, and a unit test
asserts nothing is currently using it — a model added before it is measured is degraded rather than
broken, and the test is where that shows up.

### Not verified

Nobody has installed any of the eighteen through the screen. `BENCH_CHECK.md` carries it as a
by-hand item. What is verified is that the sizes are right and that the check accepts them; that a
20 GB download completes, renames, and starts a server is a separate claim and this run did not make
it.

---

## 2026-08-31 (KNEG-96) — the half of the self-heal that was missing

`d489471` taught `LocalTranscription::start_model` to health-check the port it had recorded and
start a new server when nothing answered. That was the right fix for the symptom in front of it —
pressing *Use for dictation* handed back a dead port — and it left the two paths that actually
carry audio untouched. `RouteTranscriber::local_server` and `MediaImportRuntime::local_server` were
the same three lines: read the recorded port, build a `WhisperServer`, send. Neither asked whether
anything was listening.

So the state that produced four failed dictations on 2026-08-28 was half cured. The button
recovered; **dictating did not, and neither did importing** — the worse of the two, because a
dictation whose server has died can be spoken again and an imported recording generally cannot.
Both now health-check the recorded port and start the remembered model again when it has gone.

### `Revive` is a trait, and the choice is the persisted one

- **A trait rather than an `Arc<LocalTranscription>`.** The two callers want one sentence's worth of
  capability — *start the remembered model, tell me the port* — and handing them the runtime would
  hand them the installer, the reaper and the catalogue as well.
- **Required, not `Option`.** A build that forgets to supply it is a build where a lost server
  silently stays lost, which is the defect. Requiring the field makes forgetting a compile error —
  the lesson from `key_ref: None`, which flipped a manifest entry to reachable for a client that
  could not connect.
- **The *persisted* model, not the in-memory one.** By the time anyone revives, `forget_port` has
  cleared the model alongside the port; they go together on purpose, since a model name with no
  server behind it is the claim that caused this. The persisted choice is also what startup reads,
  so reviving mid-dictation cannot bring back a different model than a relaunch would.
- **Three named states instead of `Option<u16>`.** `Recorded::{Absent, Live, Gone}`, produced by a
  pure `classify(recorded, answering)` so the reading can be tested without a server — the half that
  was wrong. "No server was ever started" and "a server was started and has gone" had been getting
  the same answer: the recorded number, handed to a transcription that then failed against it.

### A second defect, found by the fix rather than by a bench run

The local engine was being resolved on **every** dictation, before anything looked at the transport,
and the executor consults it only in its `Transport::Local` arm. Harmless-looking, and it meant a
sherpa model that was selected but could not be built failed a dictation **bound for a cloud
provider** — `local_engine` returns `Err` for that case and the `?` ran first. Resolving the engine
only for a local route fixes it and removes a loopback health check from every cloud dictation at
the same time. No test caught this because no test paired a broken local selection with a remote
transport.

### Written, not verified

The decision is covered by five new tests (1310 passing). The round trip is not: nothing here has
killed a real `whisper-server` and dictated. Listed as a by-hand item in `BENCH_CHECK.md`, and the
row that used to read *a dead local server now repairs itself* has been narrowed to the link the
2026-08-28 run actually exercised — the button.

**And the underlying question is still open.** Why the child exits unattended is not answered by
any of this; it has now happened three times. KNEG-96 carries the two candidates and how to tell
them apart from the first two log lines after a restart.

## 2026-08-27 (merged security fixes) — six fixes, a stronger merge, and a broken gate

Six fixes landed on `dev` through PRs #7–#14, authored outside this session, after the plan closed:
a Corti environment forced to one DNS label, a Vertex region forced to one DNS label with the
service account's `token_uri` pinned rather than trusted from pasted JSON, Microsoft Graph
pagination URLs constrained and bearer requests pinned, Deepgram transcript memory bounded, and URL
import disabled. Three things about that are worth keeping.

**The Microsoft merge produced a better check than either branch wrote.** PRs #10 and #11 both
edited `microsoft.rs` — one constraining pagination URLs, one pinning bearer requests — and the
merge resolved to a single `validate_graph_url(url, expected_path)` that pins scheme, host, port,
credentials, fragment *and* the exact path. That is strictly stronger than either branch alone. It
also orphaned `use url::Url` and `const GRAPH_HOST`, which belonged to the version that lost. Both
were dropped rather than wired back in: restoring them would have meant restoring the weaker check
beside the stronger one.

**The merged branch did not pass `cargo clippy --workspace --all-targets -- -D warnings`.** Fourteen
errors: the two orphans above, one `field_reassign_with_default` in `deepgram_socket.rs`, and eleven
dead-code errors in `media.rs`. None is a defect in the fixes; all are the residue of removing a
call site without removing what only that call site used. This is the first concrete cost of the
CI triggers being commented out — every one of the fourteen would have been caught before merge.
The pause is deliberate and still stands; the cost is now measured rather than hypothetical. See
"2026-08-25 (CI paused)" below.

**Dormant, not deleted, and said so in the type system.** Withdrawing `media_import_url` as a Tauri
command made the entire URL-import path unreachable: two IPC enum variants, two error variants,
three constants, four functions. The manifest note says the backend is dormant, so deleting it
would have contradicted the record — and re-opening the entry point would then be a rewrite rather
than a decision. Each item carries `#[allow(dead_code)]` pointing at a new `URL IMPORT, DORMANT`
section in `media.rs`'s module doc, which states why the entry point is closed and what re-opening
requires: every address yt-dlp resolves, every redirect it follows, and every request its
extractors generate checked against the policy. Their tests still run. The alternative considered
and rejected was a blanket `#![allow(dead_code)]` on the module, which would have hidden genuinely
abandoned code alongside the deliberately dormant kind.

**What the withdrawal costs, stated plainly:** `media:url-import` goes `reachable: false`, parity
goes 7 unreachable to 8, and this is the first entry on that list that regressed rather than never
having been built. Audio and video import are untouched — they take a local path and fetch nothing.
Task 20's own finding pointed here: the up-front literal-host check was never the weak part, and no
amount of strengthening it reaches DNS rebinding or an extractor's own requests.

## 2026-08-27 (Task 19) — reconciling the record, and the ACTIVE-status audit

The last task in the plan, and the only one whose entire job was making claims match reality
rather than building anything. `docs/BUILD_PLAN.md` opens with its own rule — "when something here
becomes false, edit it rather than appending a note" — and this entry, plus the edits it describes,
is that rule applied to the whole run's paper trail: `BUILD_PLAN.md`, `INTEGRATION_PARITY.md`,
`COMPLETION_PLAN.md`, `PLATFORM_SUPPORT.md`, `PORTING_MATRIX.md`, `BENCH_CHECK.md`, this file, and
several source doc comments and manifest fields.

### The ACTIVE-status audit

`verify-parity.mjs` defines `ACTIVE` as "statuses that assert a working implementation exists" —
`ported`, `ported-with-new-rust-implementation`, `rewired-to-direct-byok`,
`replaced-with-local-equivalent`, `platform-specific`. Mid-run, a reviewer found
`meeting-stream:tinfoil-realtime` carrying `status: "ported"` while no Tinfoil meeting client exists
anywhere in the codebase — the identical pattern `platform:aec` had just been corrected for — and
the controller ruled that Task 19 would audit every `ACTIVE` entry rather than patch that one
instance by hand.

The audit read all 80 entries whose status was in `ACTIVE` at the start of this task (three text
passes over the whole manifest for language like "implements none", "declined", "refused",
"ClientNotImplemented", plus a manual check of every ambiguous case) and found three overclaims,
including the one already flagged:

| Entry | Was | Reality | Now |
| --- | --- | --- | --- |
| `meeting-stream:tinfoil-realtime` | `ported`, backend `crates/meeting-core` (a directory) | No Tinfoil meeting client exists; `capabilities.rs` declares only the refusal reason | `temporarily-deferred` |
| `transcription:tinfoil` | `rewired-to-direct-byok` | `clients::shape()` returns `TranscriptionError::ClientNotImplemented` for it; nothing else implements it | `temporarily-deferred` |
| `calendar:apple` | `platform-specific` | `kw_calendar_core::apple`'s own module doc: "deliberately unimplemented by anything in this crate" on every platform including macOS | `temporarily-deferred` |

Two entries that looked like plausible false positives on a text scan turned out not to be, and are
recorded here so the audit's negative results are visible too: `meeting-detect:facetime` is real,
`#[cfg(target_os = "macos")]`-gated detection code that runs and is tested when compiled for macOS —
platform-specific in the sense the status actually means, unlike `calendar:apple`'s "described,
implemented nowhere on any platform". `reasoning:tinfoil` (as opposed to the two entries above) has
a genuine OpenAI-compatible client in `reasoning-core` and is reachable; only the two entries whose
proposition requires an attested socket or an unattested-POST refusal are declined.

**A fourth, adjacent overclaim outside the `ACTIVE` set entirely.** `developer:agent-skills` (`kind:
"documentation"`) carried `status: "ported"` and `target: "docs/agent-skills/"` — a directory that
does not exist anywhere in this repository, and neither do any rewritten `SKILL.md` files.
`verify-parity.mjs`'s `incomplete-documentation` rule checks only that a documentation entry *names*
a target, never that the path exists on disk, so nothing caught this, and the entry sat outside the
`ACTIVE` audit too: a `kind: "documentation"` entry `continue`s past the `ACTIVE` check entirely,
regardless of its status. Same defect, one step earlier than the pattern this whole audit was
looking for — a claim that specific work was done, when it was not. Not fixed by writing the missing
docs, which this task's mandate does not extend to and which would risk producing inaccurate
documentation under time pressure; corrected to `temporarily-deferred` with a `deferral` block
naming what is actually needed (someone to write the rewrite) and no false claim in the meantime.

**The vocabulary gap.** `calendar:apple`'s move to `temporarily-deferred` fits the term's existing
meaning exactly — the same shape as `platform:aec`: no macOS machine to write or verify an EventKit
binding against, a resource gap with named dependencies. The two Tinfoil entries do not fit it at
all: both are refused on principle, permanently, not blocked on a toolchain or a decision anyone
expects to reverse. This manifest's `statusVocabulary` has no "declined on principle" term. Rather
than invent one silently — the brief was explicit that this is not an option — each entry's
`deferral.why` says plainly that `temporarily-deferred` is a compromise chosen only because it is the
closest status that stops asserting an implementation exists, and that "temporarily" should not be
read literally. Both entries needed a `deferral` block to satisfy the gate's `incomplete-deferral`
rule for the status, which they did not have before (nothing required one under their old, wrong
status).

Measured effect on the gate's own summary, all four corrections together: `ported-with-new-rust-implementation`
52 (unchanged), `rewired-to-direct-byok` 22 → 21, `removed-vendor-service` 18 (unchanged), `ported`
4 → 2, `temporarily-deferred` 4 → 8, `platform-specific` 2 → 1. Total still 102; the 7-unreachable count is
unaffected, because all three entries already carried `reachable: false` — this audit was entirely
about the machine-readable `status` field lying underneath an honest `reachable` claim, which is the
subtler half of the same defect class: a reader who checks only `reachable` was already told the
truth, but a reader (or a future tool) that trusts `ACTIVE` status as "implementation exists" was not.

### Smaller corrections, same audit pass

- **`media:{audio,video,url}-import`'s `backend` said `"crates/notes-core"`**, which holds no import
  code. The real implementation is `MediaImportRuntime` in `apps/desktop/src-tauri/src/media.rs`.
  Same class as `platform:aec`'s corrected `backend` — a location that was simply wrong, independent
  of the status question. Fixed with a note recording the correction rather than a silent edit.
- **The manifest mixed `"note"` and `"notes"` field names** — `meeting-stream:openai-realtime` and
  `meeting-stream:local` used the plural, every other of the 100 entries used the singular. Renamed
  to `note`; nothing in `tools/integration-audit/*.mjs` reads either field name specifically, so this
  was a pure rename with no behaviour to preserve.
- **`docs/NETWORK_BOUNDARY.md`'s "SSRF guards for URL import" section and `docs/SECURITY.md`'s
  matching sentence both said URL import does "DNS resolution followed by rejection of private and
  link-local addresses".** `media.rs` resolves no names at all — it does a literal-host check before
  yt-dlp ever runs, and yt-dlp's own fetch (DNS included) is unobserved. That planned-but-not-built
  description was flagged during Task 20's review and left for this task, since by then
  `NETWORK_BOUNDARY.md` already had a correct "What none of this stops: DNS rebinding" section
  answering the identical question the other way. Both rewritten to describe the real mechanism and
  point at each other rather than disagree.
- **`crates/network-policy/src/lib.rs`'s module doc claimed "No other crate declares `reqwest` as a
  dependency".** False before this run (`calendar-core`, `local-api`, `reasoning-core`, `sidecar`,
  `transcription-core`, `provider-probe` and both `tools/knegiswhisper*` binaries all did, to chain
  onto the `RequestBuilder` `NetworkPolicy::{post,get,loopback}` return) and stayed false throughout
  it. Corrected to the accurate, narrower claim — this crate owns the only `Client` any part of the
  desktop app's own egress path *constructs* — with the two real exceptions named: two test-only
  bare clients confined to their own test binaries, and `tools/knegiswhisper`'s CLI client, which
  talks to the local API over loopback and is therefore not egress under this project's own "loopback
  is not egress" rule.
- **`docs/BENCH_CHECK.md` item 2 for the updater told a person to paste a public key into
  `tauri.conf.json` and press the button again.** `plugins.updater.pubkey` is compiled into the
  binary by Tauri's `generate_context!`, so that instruction cannot work without a rebuild in
  between. A by-hand check that cannot be followed as written is worse than most defects, since it
  is the one document in this project meant to be executed literally by a person at a machine.
  Corrected to require the rebuild explicitly.
- **`docs/PLATFORM_SUPPORT.md`'s Calendars table said Apple was "EventKit — unverified"**, the same
  word used for Google and Microsoft's genuinely-written-but-uncalled code. "Unverified" undersells
  the actual gap — nothing is implemented, on any platform — so the row and a short note were
  corrected to say so plainly, distinguishing it from the two rows that really are only unverified.
- **Stale narrative counts**, none adjusted by arithmetic — each recomputed from the file it
  describes: `docs/BUILD_PLAN.md`'s "45 of 99 integrations" and "5 of 13 UI surfaces do not exist",
  `docs/INTEGRATION_PARITY.md`'s matching numbers and backlog table, and
  `apps/desktop/src/views/SettingsProviders.tsx`'s doc comment ("fifteen slots, ten providers and
  five per-feature custom endpoints" — the registry now has seventeen: twelve providers, after
  `credential:assemblyai` and `credential:deepgram` were added, and the same five custom endpoints).

### What was found and recorded, not fixed

- **The flaky `kw-storage` test** the Task 8 implementer reported (failed once, passed on re-run;
  every other full-suite run this session was clean) — recorded as unresolved rather than hunted, per
  the brief's own instruction. A test that lies in either direction is a live risk to a project whose
  whole verification story rests on the gates meaning something, and it deserves a session of its
  own rather than a guess appended here.
- **`apps/desktop/src-tauri/src/meeting.rs` at roughly 1600 lines**, noted at least three times during
  this run (Tasks 1, 2, and again here) and never restructured, because every task that touched it was
  explicitly told not to. Recorded as a known shape rather than a defect: it grew for a real reason
  (three cloud clients, keyterm/language plumbing, and the meeting-notification window all needed
  something to hold their commands), and restructuring it was out of scope for every task that could
  have.
- **`SherpaModel` in the provider registry carries no SHA-256** for its model archives, unlike
  `WhisperModel`'s size check and unlike every sidecar binary's mandatory `sha256` in
  `config/sidecars.json`. Task 18's layout-verification check (does the extracted archive actually
  contain the four transducer files it should) is a real and reasonable mitigation for a *truncated*
  download, but a corrupted-but-layout-compatible archive from a compromised CDN would still install
  silently. Flagged by that task's reviewer as "worth a future ticket"; there is no future task in
  this plan to give it to, so it is recorded here instead.

---

## 2026-08-26/27 (Task 20) — the network boundary does not stop SSRF over HTTPS

The most significant finding of the whole run, and it did not come from a planned task — it came
from an implementer flagging rather than patching. Task 11 (media import) noticed that
`kw_network_policy::validate`'s `https` arm was `"https" => Ok(parsed)`, with **no host check at
all**, for any purpose. Verified directly: `https://127.0.0.1/`, `https://169.254.169.254/latest/
meta-data/`, `https://[::1]/` and `https://10.0.0.5/` were permitted under every one of the seven
purposes, and because `next_hop` re-validates each redirect through that same `validate`, a redirect
to a link-local or loopback address over HTTPS was *followed*, not refused. `validate_websocket`'s
`wss` arm had the identical gap, and its own doc comment claimed the rules were shared with `https` —
so once one side was fixed, leaving the other would have made that doc comment newly false rather
than merely incomplete.

An earlier brief in this run had asserted "`NetworkPolicy` already re-validates every redirect hop —
that is the SSRF guard" for URL import. Half true: it re-validates, and the validation it re-runs did
not reject a private target sent over TLS. A valid certificate says nothing about whether a host is
on the public internet or on loopback, and the code was treating "https" as proof of the latter.

**Fixed centrally, as its own task, in a worktree.** `network-policy` is a leaf crate nearly
everything in the workspace depends on, so a half-written change to it would have broken every other
task's build if made in the main tree, and the fix's whole value depended on auditing every existing
call site for a newly-refused legitimate endpoint — the brief named finding such a conflict a
*valuable* outcome, not an obstacle, and none was found. The policy already existed in the file:
`allows_plaintext_private()` already restricted private-space access to
`ExplicitlyConfiguredSelfHostedEndpoint`. The gap was in enforcement, not in policy — the `https` and
`wss` arms simply never consulted it.

### The review found a Critical the implementation had not

A trailing dot defeats the whole predicate: `https://localhost./` has host `"localhost."`, which
fails every string rule in `is_private_host` — not equal to `"localhost"`, not ending in `.local`,
not a valid IP literal, and still containing a `.` so the single-label fallback never fires either —
and `getaddrinfo` on this machine genuinely resolves `localhost.` to `127.0.0.1`. The identical miss
existed in the vendor blocklist (`openwhispr.com.` matched neither the exact nor the suffix branch of
`is_blocked`), sitting under a test *named* `case_and_trailing_dot_do_not_evade_the_blocklist` whose
body tested only the case variants — a test whose name claimed coverage its body did not have, the
same defect class this project keeps finding in itself, one level up, on top of a "no vendor
dependency" constraint. Both fixed by `trim_end_matches('.')` upstream of every comparison in both
functions, closing the whole `localhost..` class rather than one instance.

### The completeness bar rose the moment this landed — fail-closed became fail-open

Before the fix, a false negative in `is_private_host` meant a plaintext request to that address was
*refused* — the plaintext arm only allows what the predicate says is private, so a miss loses
permission rather than gaining it. After the fix, the identical false negative means an HTTPS or WSS
request to that address is *allowed*, because the private check is now what refuses it there. The
function did not change what it is for; what changed is that a gap in it now bypasses a control
rather than only breaking a convenience — which is why the trailing-dot miss, harmless in the old
fail-closed world, was a Critical in the new one, and why every remaining gap in `is_private_host`
now matters more than it used to.

### Widened deliberately, in the same fix: CGNAT and the rest of `0.0.0.0/8`

`100.64.0.0/10` (carrier-grade NAT's shared address space, a standard SSRF target) and the rest of
`0.0.0.0/8` were added to the private set. Both cost nothing real to refuse, since the self-hosted
purpose stays exempt for whichever endpoint someone deliberately points at one — the same reasoning
that keeps the private-range exemption itself narrow to one purpose. This widening cuts both ways:
`http://100.64.0.1/` and `http://0.1.2.3/`, previously refused for every purpose including the
self-hosted one, became reachable in the clear for that one purpose exactly as the rest of the
private range already was — recorded plainly in `NETWORK_BOUNDARY.md` rather than only the
restricting half of the change.

### What was found and deliberately not closed

- **`::ffff:0:a.b.c.d`** (the IPv4-translated form, RFC 8215) still classifies as public — the SIIT
  source prefix is unrouted on an ordinary host and a `connect()` to it fails rather than reaching
  loopback, unlike `::ffff:a.b.c.d`, which a dual-stack kernel genuinely delivers.
- **NAT64 (`64:ff9b::/96`) and 6to4 (`2002::/16`)**, raised unprompted by the re-reviewer as *more*
  common in real networks than the form above. Same reasoning, same acceptance, recorded together
  deliberately — if this family of embeddings is ever closed, it should be closed as a family, by
  auditing every RFC-defined way to fold an IPv4 address into 128 bits, rather than one prefix at a
  time as each is separately noticed.
- **`blocked_hosts()` lowercases configured vendor hosts but does not strip trailing dots from
  them**, an asymmetry with `is_blocked`'s now-normalised input. No live consumer — every entry in
  `config/forbidden-domains.json` is written by this project without a trailing dot.
- **DNS rebinding is out of scope, deliberately.** The check runs against the literal host in the URL
  at validation time, before any connection is attempted; it has no view of DNS. Closing it needs a
  check against the address actually dialled, at connect time, which is a materially different and
  harder problem than the ones this fix addresses, and was explicitly not attempted.

All three parked items are recorded in `NETWORK_BOUNDARY.md`'s "Known, accepted residue" section as
decisions, not oversights — this project's convention throughout the run for a gap it chooses not to
close: name it, say why, and say what would have to change for that answer to change.

`Task 11`'s companion finding — `is_private_host`'s `V6` arm never called `to_ipv4_mapped()`, so
`https://[::ffff:127.0.0.1]/` read as an ordinary public address — was folded into this same fix
rather than given its own round, since both agents were editing the identical function and Task 11's
own local guard delegates to it.

---

## 2026-08-26 (chunks E–J) — the reachability rule, stated once and applied four times

`reachable: true` means a user can *configure* the integration through a named, **built** surface —
not that the underlying code runs correctly, and not that a probe proved the runtime works. This was
settled early (`transcription:tinfoil`, declined rather than pending) but re-litigated, unprompted,
four separate times across the second half of this run — each time because a controller brief's own
arithmetic or premise had quietly collapsed "the code works" into "a person can reach it", and each
time an implementer caught it by flagging the discrepancy rather than complying with the wrong
instruction.

**1. `calendar:apple` (Task 8).** The brief's own count assumed flipping it to `reachable: true`
would take parity from 14 to 11. The implementer did as instructed, then flagged that the flip was
"semantically strained since nothing is implemented" rather than silently accepting the number.
Overruled: `calendar:apple` → `reachable: false`, and the real count is 12, not 11. Nothing about
Apple Calendar is configurable — the entry's own note admits `AppleCalendarSource` "implements none
of it, on any platform" — and naming the reason honestly on screen (which `Integrations > Calendar`
does) is not the same claim as reachability. The precedent this drew on was already in the manifest:
`transcription:tinfoil` lists its refusal on screen and stays `reachable: false` too.

**2. The two sherpa Parakeet models (Task 18).** The probe measured a real runtime — the pinned
`sherpa-onnx-offline` CLI transcribing both pinned Parakeet archives to the same words whisper's
`tiny` model produces — and a first pass flipped both to `reachable: true` on the strength of that
result. Caught before the chunk closed: `SettingsTranscription.tsx` told the user directly "the
sherpa-onnx sidecar, which is not built yet" while the manifest claimed the opposite, and the two
statements contradicted each other because both were wrong in different directions. No Tauri command
or Settings selector exists for choosing a Parakeet model, so both entries reverted to
`reachable: false`, on a narrower and more honest ground than before the measurement: a proven
runtime with a specifically named missing piece, not "blocked on sherpa" as a whole.

**3. Task 11's SSRF framing.** Not an arithmetic error but the same species of premise error: a
brief asserted "`NetworkPolicy` already re-validates every redirect hop — that is the SSRF guard"
for URL import. The implementer's own module doc in `media.rs` states plainly that `import_url` hands
the URL straight to `yt-dlp` as a subprocess and never calls `download_to_file` in production, so
that re-validation mechanism — real, and proven for the purposes that do use it — was never on the
real fetch path for URL import at all. This is the finding that led directly to Task 20.

**4. Task 12's internal contradiction (the fourth instance).** The brief's own text disagreed with
itself — "11 → 8" in one line, "10 right now" in another — and the implementer flagged the
inconsistency rather than reconciling it silently in either direction, then measured the real number
independently with `git stash` against the pre-change tree: parity moved from **10 to 7**, not 11 to
8.

The pattern across all four: an implementer measuring or reading the actual state, rather than
trusting a controller's stated arithmetic, is what kept the record honest each time. None of the four
corrections changed what got built — only what the manifest was allowed to claim about it.

---

## 2026-08-26 (bench check) — three findings, and a probe that had verified less than it looked like

Ran everything that can be checked without a person at the keyboard: the two chunk-D probes again, a
new credential probe, the CLI against the live application, injected chords driving real dictations,
and the resumed whisper server handed a synthesised WAV. Full record in
[BENCH_CHECK.md](BENCH_CHECK.md); this is the reasoning.

### The hook probe had verified less than it appeared to

`keyhook_probe` reported *installed, fired exactly twice for two injected presses, uninstalled
cleanly*. Every word true, and it was offered — by me, in a commit message — as evidence that
modifier-only hotkeys worked. They did not: the callback emitted the event and returned, so
`Control+Super` announced itself in the interface and started no dictation.

The lesson is not "the probe was wrong". It is that a probe verifies the link it exercised, and
naming that link is part of reporting the result. `BENCH_CHECK.md` now opens with that rule and each
row says which link it covers, because the alternative is a table of green cells that quietly implies
the ones between them.

Injecting `Control+Alt` this time started a real microphone capture **66 ms** after the chord, and
four presses drove four alternations. That is the link that had been missing.

### Finding: sided modifiers are built and unreachable (closed 2026-08-31, KNEG-35)

`keys.rs` expresses `RightControl+Super` — the headline capability of having a low-level hook at
all, since the cross-platform API cannot see which side a modifier is on. `PLATFORM_SUPPORT.md` said
"Built with the same hook". Both true, and there is no accelerator a user can type that reaches it:

```
     RightControl+Super -> Standard { accelerator: "RightControl+Super" }
RightControl+RightShift -> Invalid { reason: "it names 2 non-modifier keys; a shortcut may have one" }
```

`hotkey::MODIFIERS` has nine entries and no sided spellings, so `classify` reads `RightControl` as
*the key*. The first goes to the system shortcut register, which is precisely the mechanism that
cannot distinguish sides. The second is refused with a message blaming the user's spelling for our
own missing alias — the third time that exact shape has appeared in this project, after the `Ctrl`
alias and the four dead hotkeys.

Not fixed here. It is one entry in `MODIFIERS`-adjacent parsing plus a decision about what the
settings field should accept, and it belongs with whoever next touches the hotkey editor.

### Finding: the local API token file has no permissions of its own on Windows

`discovery::restrict_file` under `cfg(not(unix))` does nothing and returns
`Permissions::InheritedFromProfile`, with a comment saying the file "inherits the profile
directory's ACL, which normally grants this user and the administrators group". `icacls` on this
machine disagrees: every entry inherited, and two of them a local group and an unresolved SID with
Modify — neither the user nor the administrators.

My first reading was that the code was honest and only the documentation overclaimed. That was
wrong, and reading `Permissions` rather than just `restrict_file` is what showed it. Three places
state what the permissions are and not one of them looked:

- The code comment reasons about what an inherited ACL "normally" grants.
- `Permissions::is_as_expected` returns **`true`** for `InheritedFromProfile`, under a doc comment
  defining that as "as restrictive as the platform allows". Windows allows an explicit owner-only
  DACL, so it is not. `Integrations > Local API` warns only when that flag is `false`, so it stays
  silent — under the sentence *"readable by your user account and by administrators, which is what
  your profile directory allows"*, naming two trustees that are neither.
- `docs/SECURITY.md` said the file "is written with owner-only permissions (`0600`)", flatly, for
  every platform. A security document asserting a control that does not exist on the platform the
  application runs on is worse than saying nothing, because it stops anyone looking. Corrected in
  place, per platform, with the measurement.

This is the `contentProtected` pattern with a different name: a control that is not applied,
described by a string that assumes what applying it would have achieved. The fix is the discipline
the Unix branch of this very function already uses — set it, read it back, report what came back —
and until that lands `is_as_expected` should be returning `false` here.

Not fixed here either. An owner-only DACL through `SetNamedSecurityInfo` plus a read-back is real
`windows-rs` work, and it should land with the read-back rather than without it.

### Finding: the CLI hides failed dictations

`history list` renders `id, when, provider, text`. A failed dictation has neither a provider nor
text, so it prints two dashes and says nothing — while `/v1/transcriptions/list` returns
`"status": "failed"` and a precise `errorMessage` that the dashboard does show. The API had it, the
renderer dropped it, and phase 6 is marked verified.

I nearly logged a fourth finding here: my first query used
`coalesce(text, error_message, '')` and `text` is `''` rather than `NULL` for a failed row, so it
looked as though nothing had been stored. The row was fine; the query was wrong. Worth recording
because the check that saved me was reading the column list rather than believing my own output.

### Judgement calls

#### A credential probe, added because the only implementation in use had no test

Every test of `CredentialStore` runs against `MemoryCredentialStore` — correctly, since a test suite
must not write to a developer's keychain. The consequence went unnoticed: `OsCredentialStore`, the
one the application actually uses, was covered by nothing at all.

`crates/security/examples/credential_probe.rs` closes it, in the shape the two chunk-D probes
established. It uses a slot the provider registry does not declare, stores a value that is not a
credential, **compares rather than prints** — a probe that echoes what it stored would echo a real
credential the day somebody pointed it at one — and checks the distinction the application depends
on: a missing credential must report `NotFound`, not `NoBackend`, or "you have not entered a key"
becomes "this machine has no keychain".

It passes. Windows Credential Manager works here.

#### Set `transcription.localModel` directly rather than waiting for a button

The resume path (`9f0f29d`, written the day before) reads that setting, and the setting was absent
because nobody had pressed **Use for dictation** since the feature existed. Writing `"tiny"` into it
is exactly what `local_server_start` writes. What is under test is the code that reads the setting,
and how the setting arrived does not change that.

It worked, first try: `sidecar ready sidecar=whisper port=8178 pid=7788` then `resumed the local
model server`. Left in place, because it is what makes dictation work at the next launch.

#### Handed the whisper server a synthesised WAV when the microphone leg would not cooperate

The speech gate refused synthesised speech played through the speakers
(`reason=InsufficientSpeech duration_ms=4850`). Almost certainly the AMD microphone array cancelling
its own speakers, which is what echo cancellation is for — so it is evidence about the room, not
about the gate.

Rather than conclude anything from that, I posted the same synthesised speech to
`127.0.0.1:8178/inference` directly: `{"text":" The quick brown fox jumps over the lazy dog.\n"}`.
That verifies the resumed server and leaves exactly one leg unverified — microphone into the gate —
which is now the first item on the list for a person. Reporting one unverified leg is worth more
than a green tick over a path I could not actually drive.

### Observed and not fixed

- **`Control+Alt` is AltGr.** On a Nordic or German layout Windows generates left-Control plus
  right-Alt for `@ $ € { [`, and `EitherSide` matches both. Injecting exactly that started a
  dictation. The chord fires on the second modifier going *down*, so the rule that an ordinary key
  disqualifies a modifier-only chord cannot save it — that rule catches a key already held, not one
  pressed a moment later. The shipped default is unaffected and nothing warns anyone who picks
  `Control+Alt`.
- **WASAPI loopback from an idle output device delivers no callback at all**, not silence. The probe
  says so honestly, but at the API "capture is broken" and "the far end was quiet" look identical.
  Chunk E should decide what that means before a meeting recording does. *(Chunk E shipped without
  it; settled on 2026-08-31 as KNEG-38 — the two are named rather than separated, because they
  cannot be separated, and the third case hiding with them can be and now is.)*

### What the run left on the machine

`hotkey.dictation` was changed to `Control+Alt` to exercise the hook and **restored** — it must not
stay that way on this keyboard. `transcription.localModel` was left set. Two failed transcriptions
are real records of these attempts and were left alone. The database was copied first.

---

## 2026-08-26 (honest hotkeys) — four shortcuts that registered and did nothing

`HotkeyAction` declares five actions. `shortcuts.rs` dispatched with
`if action == HotkeyAction::Dictation`, so the other four registered a real OS shortcut, claimed
the chord from every other application on the machine, emitted an event nothing acted on, and fell
off the end of an `if`. A user could bind chat agent to `Control+Shift+Space`, press it, and get
silence — with the settings screen showing a tidy accelerator and no problem beside it.

Same class as `electronPresent` and `recording_indicator_visible`: a confident answer from the half
of the path that worked.

### The second half of the same defect, found while fixing the first

The keyboard hook that landed the day before had it too. Its callback emitted `HOTKEY_EVENT` and
returned. Nothing called `dictation::on_hotkey`, and the frontend's `onHotkey` only writes a "last
fired" line — so `Control+Super`, the *default* dictation hotkey, announced itself in the interface
and dictated nothing.

The probe that verified the hook is honest about what it checked: installed, fired exactly twice
for two injected presses, uninstalled cleanly. All true. It verified that the hook *fires*, and
"the hotkey works" is a different claim. Worth remembering the next time a probe is offered as
evidence — ask which link it exercised, not whether it passed.

### Judgement calls

#### A fifth `Registration` state, rather than reusing `NotRegistrable`

The plan said to report an unhandled action as `NotRegistrable` with a plain reason: no new type,
no new rendering, and the settings screen starts telling the truth through a channel it already
reads. Tempting, and rejected.

`NotRegistrable` means *the accelerator* cannot be taken — modifier-only, or malformed — and the
user fixes it by typing a different one. `Control+Shift+Space` is faultless. Filing it under
"not registrable" would blame the accelerator for the absence of a feature, and this file already
has an entry about a message that blamed a user's spelling for our own missing alias. The reasons
matter more than the fact: they need different words because they need different actions, and only
one of them is the user's to take.

So `Unhandled { accelerator, reason }`, and `changeLabel` says "Saved. The chat agent is not built
yet." rather than "Saved, but not working" — which would send somebody hunting for a typo in a
correctly spelled shortcut.

#### Not registered at all, rather than registered and ignored

The active harm was not the silence; it was the theft. A global shortcut for an action nothing
handles takes `Control+Shift+Space` away from every other application in exchange for nothing.
Four of them. The chord is now left alone, and the reason string says so, because "we deliberately
did not claim these keys" is a thing a user might want to know.

#### The dispatch table is data, and that was forced by a crash

The design is one function both paths read, so the register path cannot offer an accelerator the
fire path will not handle. First attempt returned the handler itself —
`Handler::Rust(fn(&AppHandle))` — on the reasoning that a function pointer makes the coupling
structural: making an action live means putting a function in the table, and both paths follow from
that one edit.

It made the whole test binary unloadable. Every test in the desktop crate died at
`STATUS_ENTRYPOINT_NOT_FOUND` (0xc0000139) *before any of them ran* — not a failure, a process that
could not start. Bisected to the three new tests that called the lookup, and confirmed with a
one-line probe:

```rust
#[test]
fn probe() { let _f: fn(&AppHandle) = crate::dictation::on_hotkey; }
```

That alone reproduces it. Naming the handler as a value keeps it, and the Tauri runtime it reaches,
alive in the test binary — and a `cargo test` executable has no WebView2 beside it. Calling it from
inside a function no test reaches is fine, because the linker drops the whole path.

**This is a general constraint on testing in this workspace, not a quirk of one file:** a unit test
may exercise a decision about Tauri-dependent code, and may not hold a reference to the code
itself. So `Dispatch` is a plain enum naming its handler, `unhandled_reason` is data and testable,
and the pointer appears at the two call sites only. The compiler still enforces the coupling —
adding a variant breaks both `match`es — which is the guarantee that was wanted, checked at each
site instead of carried in a value.

#### The startup warning loop stays quiet about it

`register_all` warns per accelerator when an action has no working hotkey, with the reason, because
"another application owns it" and "this is two modifiers and no key" need different fixes. Four
unhandled actions would have added four warnings to every launch, all restating what the plan says.
They log at `debug` instead. A warning that fires every time on a designed state is how a log stops
being read.

The condition is read from the dispatch table rather than inferred from the results, so it cannot
disagree with what was actually done.

#### `report_for` split out of the `hotkeys` command

The command takes Tauri state, which is why the interesting part of it had no test. Splitting the
report construction into a plain function made the two new command-level tests possible. `unusable`
is now the union — no live accelerator, for any reason — and `unhandled` is the subset with a
reason, because a caller asking "is this action dead?" should get one answer and a caller rendering
it needs the words.

### Also corrected

`Accelerator::ModifierOnly`'s doc comment still said the hook "this application does not yet have
on any platform". That stopped being true when the hook landed. Same defect as the frontend string
that asserted a platform fact — a doc comment can rot into a lie as easily as a label.

Added `Accelerator::text()` while I was there: three call sites were each re-deriving the
accelerator text per variant, one of them through a match arm that was unreachable.

### Left undone, deliberately

The four actions still have no features. This chunk makes the interface honest about that; it does
not build them. Their home is phase 10 in [COMPLETION_PLAN.md](COMPLETION_PLAN.md), and
`nothing_handles_an_action_that_is_not_dictation` is a tripwire: the day one of them gains a
handler, that test fails and asks for the plan and `PLATFORM_SUPPORT.md` to be updated in the same
commit. Leaving the docs describing a state that has ended is how four dead hotkeys survived this
long.

826 tests, clippy, fmt, tsc, vite build and all contract gates green.

---

## 2026-08-26 (chunks B and C) — the backends behind the screens

Chunk A gave every working backend a screen. B and C are the other direction: the backends that
were declared and refused, made real. 26 to 45 reachable.

### Three refusals kept, and why none of them is laziness

The temptation in a chunk like this is to make everything green. Three things are still refused,
and each refusal is the correct answer rather than an unfinished one.

**Tinfoil.** Its whole proposition is an attested enclave — the client verifies an attestation
document against a hardware root of trust before sending anything. An ordinary HTTPS POST to the
same host transcribes perfectly well and provides *none* of that, while appearing in the UI as
"Tinfoil". `route.rs` already refused a Tinfoil host configured as a plain custom endpoint for
exactly this reason; writing the client as an unattested POST would have defeated that refusal
from the inside. So `ClientNotImplemented` stays, and it now carries the reason instead of the
generic "not implemented yet. Choose a provider that uses the standard API" — advice written when
the answer was the same for all four, and wrong now that three work.

**sherpa-onnx.** The plan said "same sidecar pattern". It is not: 276 of the 303 release assets
are `.tar.bz2`, which `install::extract` cannot open; the binaries are a one-shot CLI and a
WebSocket server rather than an HTTP endpoint, so neither `Transport::Loopback` nor `HttpHealth`
applies; and the per-model file layout differs between the Parakeet and Nemotron families. Adding
bz2 support on its own was considered and rejected — an archive format with no consumer is the
scaffolding this workspace avoids.

**Enterprise live calls.** Bedrock's signing is verified against AWS's published vectors, which is
a real guarantee about the *signature* and says nothing about whether Bedrock accepts the request.
`PLATFORM_SUPPORT.md` now has a per-provider table keeping those apart.

### The defect chunk C found

`route.rs` defaulted Corti's environment to `us` and its tenant to `base`. Those look like
placeholders and are not: they compose a live endpoint under a tenancy nobody chose, so an
unconfigured Corti would have sent the user's audio *and their credential* there. That is the
silent-substitution class the brief rules out by name, sitting inside the function written to
prevent it.

Worse, three route tests swept every registry provider and asserted each resolved — and they
passed **because of** those defaults. A test that exercises a default while claiming to test the
logic is a test that protects the default. They now configure the one provider that needs
configuring.

### Judgement calls worth keeping

#### `Dispatch` and `ReasoningDispatch` are asked, never listed

Both screens have to say which providers can actually be used. The obvious implementation is a
list of ids in TypeScript. Both instead call the real resolver — `route::resolve` then
`clients::shape`, and `resolve_chat` — and report what it says. Within one session that decision
paid: three providers moved from "needs a client" to "ready" and nothing in either screen changed.

#### Reading the port is what records a use

The llama server holds several gigabytes and stops itself after five idle minutes. A `touch()`
call at every use site is a call somebody forgets, so `LocalEndpoint::port()` — the only way to
find out where to send a local request — is itself the record. Status screens read
`running_port()`, which deliberately does not, because a settings window left open would otherwise
hold the memory indefinitely.

#### `tools/sidecar-pin` had to exist before `llama` could be added

`config/sidecars.json` has instructed people to use it since the first sidecar, and it did not
exist. Its first act was reproducing all three committed whisper pins exactly — which validates
the tool and the pins in the same run.

#### The generated types earned their keep three times over

`EnterpriseConfig` had `rename_all` without `rename_all_fields`, so it would have crossed the
boundary as `access_key_id` while everything else sends camelCase. `local_model` and `local_llm`
both defined an `InstallProgress`, which in one TypeScript file is a redeclaration where the later
one silently wins — the generator now refuses a name collision by assertion. And
`ModelStatus::verified_by` was a `&'static str` the frontend re-declared by hand as a union.

---

## 2026-08-25 (chunk A2/A3) — the shell, and somewhere to type a key

### What this closed

`Settings > Providers` did not exist, and it was the single thing holding back the most work:
`provider_credential_set` had been in Rust since phase 1 and `setProviderCredential` had been
exported from `ipc.ts` for as long, and **nothing called either**. Reachable integrations went
from 8 to 26 — fifteen credential slots and three transcription providers — with two new commands
and no new subsystem.

`App.tsx` went from 1037 lines holding every screen to a shell: a sidebar, a view switch, and an
error boundary. Six views, one file each, at the paths `config/ui-surfaces.json` already named.

### Judgement calls

#### Two commands, where the plan said none

[BUILD_PLAN.md](BUILD_PLAN.md) predicted chunk A would need no backend. It needed two, and both
came from the same discovery in two places — *a screen cannot be honest about a thing the backend
will not tell it*.

- **`credential_slots`.** Fifteen `provider_credential_present` calls on every read and after
  every save, or one call. One call, and the ordering and the labels come from the registry rather
  than from the screen.
- **`dictation_set_cloud_provider`.** Storing a key does not make a provider reachable if nothing
  can select it. `cloud_transcription_provider` and `cloud_transcription_model` are written
  together, never separately: changing the provider while leaving the previous provider's model
  behind resolves to a model the new provider does not offer, and `resolve_model` refuses —
  correctly, for a reason the user never chose.

#### `Dispatch` is derived from the router, not from a list

Four of the seven transcription providers resolve to `Transport::ProviderClient`, which the
executor refuses. The screen has to say so, and the obvious way was
`["tinfoil", "mistral", "xai", "corti"]` in TypeScript. That is a second copy of the match in
`route.rs:430`, and the two would part company the first time a client was written.

Instead `commands::dispatch_for` builds a `RouteSettings` naming the provider and asks
`route::resolve` what it would do. Three answers: `ready`, `needs-client`, `unresolvable`. A test
asserts the three-and-four split, so a provider that silently starts resolving is a test failure —
which is what a fallback to OpenAI would look like from here.

#### A stored key is reported three separate ways

`configured`, `dispatch`, and `connected` are three different facts and the screen never collapses
them. A key is stored; a transport exists; a real request succeeded. Only the third is "connected",
and only `probe_providers` can establish it.

The custom-endpoint slots get a fourth answer again: the key is stored and it configures nothing,
because the base URL lives with the feature that uses it and that screen is chunk B. The page says
that rather than looking finished — five slots that look like five more providers would be exactly
the false completeness this project keeps finding upstream.

#### The view switch is a `switch`

No router. The URL fragment is already load-bearing — `#overlay` selects the overlay window out of
the same bundle — and there is nothing to link to from outside a settings window. What a router
would have bought is history, and the one piece of history worth having, "reopen where I was", is
actively wrong when where you were is the screen that just failed.

#### An error boundary, because a blank window is the alternative

A thrown render in a Tauri webview is a blank window with no tab to reload and no console in a
bundled build. The boundary shows the message and offers a way to a screen that was working.

### A self-test that stopped testing anything

`verify-parity.test.mjs` had a case that stripped `data-surface="notes.export"` from `App.tsx` and
asserted the gate noticed. Splitting `App.tsx` moved that marker to `views/Notes.tsx`, so the
mutation stopped mutating anything and the test went green while proving nothing — **the exact
failure the file's own header warns about**, one level down. It now reads the file and the marker
out of the surface registry, so it cannot go stale the same way twice.

Worth stating plainly: the gate itself was correct throughout. It was its own self-test that
rotted, and only the fact that self-tests are run at all caught it.

---

## 2026-08-25 (chunk A1) — the IPC types are generated from Rust now

### The spike, and what it answered

[BUILD_PLAN.md](BUILD_PLAN.md) made A1 a gate rather than a formality: **13 files carry
`rename_all_fields = "camelCase"` on internally tagged enums**, and if no generator could express
that shape, generating the IPC types would have meant writing an emitter by hand. The instruction
was to find out rather than guess.

`ts-rs` 12.0.1 expresses it. Derived on `overlay::CaptureExclusion` — the hardest shape in the
tree, internally tagged with kebab-case variants, camelCase struct-variant fields and a nested
`Evidence` — it emitted

```ts
export type CaptureExclusion =
  | { "state": "active", verifiedBy: Evidence }
  | { "state": "unsupported", reason: string }
  ...
```

which is exactly the hand-written union it replaces. `specta` and the custom-emitter fallback were
not needed. A test now asserts that specific property directly, because it is the one that would
silently regress: `ipc_types::tests::a_tagged_enums_struct_fields_are_camel_case`.

### Judgement calls

#### One writer, not `#[ts(export)]`

`ts-rs` can export each type on its own during `cargo test`, and the obvious thing would have been
to point every derive at one file. But the types live in eight crates whose test binaries run
concurrently, and they would all have been writing that file. Instead
`apps/desktop/src-tauri/src/ipc_types.rs` names every type in one list and renders the whole file
in one pass, from one test. No race, a deterministic order, and the list itself is greppable — a
type that crosses the boundary and is not in it stands out.

#### The check is a test, not a CI step

There are already three `--check` steps in the contracts job, and a fourth was the obvious shape.
A `cargo test` assertion is better: it runs on every machine and in every job that runs the test
suite, so it cannot be forgotten the way a workflow step can. `KW_WRITE_IPC_TYPES=1` turns the same
test into the generator.

#### `ts-rs` is a normal dependency, not an optional one

It could have been feature-gated so release builds never see it. That would make a type crossing
the boundary *without* a `TS` derive a silent omission rather than a compile error, which is the
defect class this whole change exists to close. Nothing calls into `ts-rs` at runtime and release
builds strip the impls, so the cost is compile time only.

#### 64-bit integers are declared `number`, not `bigint`

`ts-rs` defaults `i64`/`u64` to `bigint`. Every 64-bit integer crossing this boundary is a SQLite
rowid, a byte count or a millisecond duration; `serde_json` sends them as JSON numbers and Tauri's
`invoke` parses them with `JSON.parse`, so a `bigint` declaration would have described a value the
frontend never receives. `Config::with_large_int("number")`, and a test.

### Two real defects the generator exposed

Both were invisible while the declarations were written by hand, and both are the same shape as the
`electronPresent` defect: a type and the thing it describes, disagreeing.

| Where | What was wrong | Fix |
| --- | --- | --- |
| `storage::import::{TableReport, RelocatedCredential, ImportReport}` | Sent `absent_columns`, `skip_reason`, `fts_rows` — **snake_case**, while every other struct in the application sends camelCase. One API with two conventions is how the next person writing a frontend type gets it wrong. | `#[serde(rename_all = "camelCase")]`. No consumer existed yet; the importer has no UI. |
| `local_model::ModelStatus::verified_by` | A `&'static str` with three possible values, which the frontend re-declared by hand as `"digest" \| "size" \| "nothing"`. Nothing held the two in step, so a fourth value added in Rust would have reached a UI that did not know about it. | A real `VerifiedBy` enum, generated into the union. |

`provider_probe::ProbeOutcome` was a third, milder case: the hand-written type said
`{ outcome: "skipped" } & Partial<SkipReason>`, which admits `{ outcome: "skipped" }` with no
reason at all — something serde never sends. The generated declaration drops the `Partial`.

### What did not change

The hand-written `invoke()` wrappers in `apps/desktop/src/lib/ipc.ts`, because the defect was never
in the wrappers. That file is now command names, argument names, and two predicates that mirror a
Rust method; every payload type it exports comes from `../generated/ipc-types`.

`EXPORT_FORMATS` is the one list still written by hand — `ts-rs` declares the union but cannot emit
a runtime array. The Rust test `every_export_format_has_the_wire_spelling_the_frontend_sends`
already pins those five strings.

---

## 2026-08-25 (CI paused) — GitHub Actions triggers commented out

Requested as a temporary pause. No reason was recorded, and nothing was found wrong with the
workflow itself — the jobs are untouched and still valid — so this is a pause, not a verdict on
CI's value. Treat it as short-lived.

### Judgement calls

- **Commented out the triggers rather than the file.** The ask was to "comment out the code", and
  the literal reading — comment out all 142 lines — produces a YAML file that parses to nothing,
  which GitHub surfaces as *Invalid workflow file* in the Actions tab. That trades silent
  green for a permanent red, which is worse than either. Commenting out only `push` and
  `pull_request` leaves a valid workflow that simply never fires on its own.
- **Kept `workflow_dispatch`.** It costs nothing while the workflow is dormant and means the
  full suite can still be run by hand from the Actions tab during the pause, which is the
  difference between "paused" and "gone".
- **Did not use `gh workflow disable`.** It is the cleaner mechanism — it takes effect across
  every branch at once and leaves no diff — but it also leaves no trace in the tree. A pause that
  is invisible in the repository is a pause a future session will not know about. The comment in
  the file, and this entry, are the point.

### Carry-forward consequence

The pause partly invalidates a claim in the carry-forward above. "macOS and Linux CI ran for the
first time on the Phases 1–4 push. If either is red, it is a first-run failure, not a regression."
was written expecting the next push to resolve it. With triggers off, it stays unresolved.

`main` also keeps its own copy of the workflow, so pushes to `main` still trigger CI until this
change is merged there. Only `dev` is actually paused.

---

## 2026-08-25 (later) — Phases 1-4

Branch `dev`, commits `f750196` .. `e820ff9`. 386 tests, all gates green.

### Bugs found by writing tests, not by reading code

Worth listing separately because these were latent and none was visible by inspection.

#### The network boundary made local model servers unreachable

`RequestPurpose::UserConfiguredAiProvider` and `UserConfiguredTranscriptionProvider` both refuse
plaintext HTTP. Both self-hosted routes were passing one of them, so a local whisper server or
llama.cpp server was refused by the policy layer before anything was sent -- and the error said
"scheme not permitted", which reads as a bug in the URL rather than in the purpose.

Underneath it, two layers disagreed about what "private" means: route resolution accepted the
whole RFC 1918 range, the policy layer accepted only loopback. So an endpoint the settings screen
would accept was refused at send time.

Fixed at the root rather than patched:

- `is_private_host` moved into `kw-network-policy` and `transcription-core::url` delegates to it.
  The security layer owns the security predicate; the two cannot disagree any more.
- The plaintext exemption widened from loopback to the private range. A model server on another
  machine on the user's LAN is an ordinary setup and refusing it means the only way to use one is
  to put a certificate on it. Audio and any credential do cross the local network in the clear --
  that trade belongs to the user, for an endpoint they typed themselves. A test asserts no other
  purpose gets the exemption.
- The purpose is now derived from the *destination*, not the feature, in both executors.

#### Tightening a forbidden-domain pattern opened a hole

`\bamplitude\b` matched `crates/audio-core`'s own DSP code -- peak amplitude, signal amplitude
-- which is the same false positive the Phase 0 audit found upstream, where every apparent hit
was `peakAmplitude`. The right fix is to match the vendor rather than the word.

The first attempt double-escaped the dot and silently stopped matching `api.amplitude.com`. It
still passed the scan, because the scan only proves nothing *in this tree* matches. A pattern
that matches nothing passes trivially.

So there is now a scanner self-test asserting the shipped patterns still catch real vendor
strings and still ignore ordinary technical English. `\bsentry\b` was tightened the same way
after the new test caught it matching "a sentry value".

The general lesson: for a denylist, "the tree is clean" and "the patterns work" are different
claims and only the second one matters.

#### A frontend type claimed a field Rust never sent

`Diagnostics` in `ipc.ts` declared `electronPresent`, so `App.tsx` rendered "not present" from
`undefined`. It looked like verification and verified nothing. Removed rather than implemented:
the absence of Electron is a build-time property provable from the dependency tree, not something
to probe at runtime.

#### The importer was silently losing rows

Per-row inserts through a 4-connection pool hit `SQLITE_BUSY_SNAPSHOT` (code 517) in WAL mode,
which `busy_timeout` does not help with because the snapshot has to be restarted rather than
waited on. It showed up as a flaky test and a table copying zero rows. Fixed by running the whole
import in one transaction on one connection, which also makes the import atomic -- it was not
before, despite the module documentation claiming it was reversible.

The report also counted skipped rows without saying why. A count with no reason is not something
a user can act on, so `TableReport` now carries `skip_reason`.

### Judgement calls

#### Corrected the plan on Windows capture exclusion

The Phase 0 audit recorded that `SetWindowDisplayAffinity` has "no documented getter" and
concluded Windows would have to report `unknown`. That is wrong -- `GetWindowDisplayAffinity`
exists and has since Windows 7. Windows now reports `active` with real read-back evidence.

Kept honest about what the read-back proves: the flag is set on the window, not that any given
screen recorder honours it. No API reports the latter from inside the process, and the UI says
exactly that rather than showing a bare green check.

#### Reported upstream's default dictation hotkey as broken rather than registering it

`Control+Super` is modifier-only and no cross-platform shortcut API can register it; upstream
uses per-key native listener processes. Registering it and failing silently would leave the user
pressing a dead key, so `classify` returns `ModifierOnly` with an explanation and a suggested
fix, and the dashboard shows it.

Added a test asserting the shortcut plugin *also* refuses it. If the plugin ever gains support,
that test fails and says to revisit the classifier -- rather than leaving a stale limitation
documented forever.

#### Renamed upstream's `proxied` transport to `ProviderClient`

Nothing is proxied through a vendor; it means the provider needs its own client rather than the
generic OpenAI-compatible POST. Given the brief forbids hidden remote fallbacks, a transport that
*reads* as a proxy was worth renaming.

#### Did not port upstream's strip-and-retry for rejected chat parameters

Upstream retries with shaped parameters removed when a provider rejects them by name, logging
loudly because "a fallback that fires on every request is a dialect bug to fix, not a rescue".
That is a sound safety net for a data table that might be wrong. With the registry as a single
source of truth and a test walking every model, the first move is to keep the table right. If a
provider turns out to need it, it belongs there with a test naming the provider.

#### Stopped meeting-core at the contract

The capability model, trait, and derived allowlist are complete; the five WebSocket clients are
not written. Each needs real credentials against a live service to verify, which cannot be done
from this machine, and a client that compiles without having ever connected is worth very little.
`is_allowed` returns true only for a provider with a client, so the gap is in the type rather
than only in a document.

### Deviations from the approved plan

- **Two unplanned crates.** `provider-probe` (the capability spans transcription and reasoning,
  so it fits in neither, and putting it in `provider-registry` would give a pure data crate a
  network dependency) and nothing else -- `platform` and `storage` were planned.
- **`verify-byok.mjs` became a feature, not a CI test.** It is a live network probe needing real
  credentials, so it cannot run in CI. Ported as `provider-probe`, which is what makes "never
  show a provider as connected without a real connection test" checkable.
- **Autostart uses `tauri-plugin-autostart`** rather than hand-rolled registry code. Less unsafe,
  maintained upstream.
- **The MDM policy layer is not ported.** Upstream's `resolveTranscriptionRoute` takes a
  fail-closed policy floor for managed installations. Not in the brief, and no substitute is
  pretended at.
- **`import_openwhispr` has no UI**, so it is deliberately absent from the integration manifest.
  Adding it there before it is reachable would be exactly the unconfigurable-backend the parity
  gate exists to catch.

### Open decisions

- **whisper.cpp source.** Went with upstream `ggml-org/whisper.cpp` at a pinned tag rather than
  the vendor org, keeping upstream's reason for pinning (a bump must not change transcription
  output between releases). One line of config to reverse if a fork is preferred. **Still needs
  the sidecar download and lifecycle work before Phase 2 is usable end to end.**
- **AEC helper + five Windows native helpers** still come from `OpenWhispr/openwhispr` release
  assets. Source is in-repo and MIT, so this is a CI build-and-publish job. Needed before
  meetings work.
- **`nircmd`** is still unpinned and unhashed. Leaning towards dropping it: it is only the
  third-tier Windows paste fallback, and `SendInput` now works.

---

## 2026-08-25 — Phase 0 + Phase 1 foundation

Branch `dev`, commits `f1a2f55` … `7c4f32f`.

### Judgement calls

#### Did not allowlist `crates/network-policy` from the domain scanner

The first real scan flagged `crates/network-policy/src/lib.rs`, because the runtime blocklist has
to name the hosts it blocks and the tests have to assert those hosts are blocked.

The obvious fix was a path allowlist entry. **Rejected:** that would blind the scanner across the
entire file that owns all outbound network access — the worst possible place to lose coverage.
A future leak added anywhere in that file would then be invisible.

Instead:

- Added line-level suppression to the scanner: `domain-scanner:allow <reason>` and
  `domain-scanner:allow-next-line <reason>`. A reason is mandatory; the bare marker does nothing.
  The exemption stays visible to anyone reading the code.
- Moved the vendor-host negative tests to `crates/network-policy/tests/blocklist.rs`, which uses
  only the public API and is covered by the `crates/*/tests/**` allowlist entry.

`lib.rs` now needs exactly two inline suppressions (the parse-failure fallback constant, and one
assertion about a specific host being in the blocklist) and is otherwise fully scanned.

Side benefit: moving the tests made them better. They now assert every blocked host is blocked
for **all seven** egress purposes — a blocklist applying to only some purposes would be bypassed
by mislabelling a request — and that lookalike domains such as `notopenwhispr.com` and
`openwhispr.com.example.org` are *not* caught by a naive suffix match.

#### Diverged from upstream on fail-closed provider dispatch

The brief requires failing closed on ambiguous dispatch. Upstream does the opposite in three
places:

| Upstream | Behaviour |
| --- | --- |
| `transcriptionRoute.ts:290-307` | terminal fallback returns `provider:"openai"`, `keyRef:"openai"` for any unrecognised id |
| `constants.ts:59` | `buildApiUrl` second-order default to `https://api.openai.com/v1` |
| `chatRouting.js` | anything outside `CLOUD_CHAT_PROVIDERS` is silently classified `local` |

Followed the brief, not upstream. Unknown provider ids now error.
`resolve_transcription_model` also rejects an empty string as a custom model id, which upstream's
`allowCustomModelId: true` path would have accepted.

This is a deliberate behavioural difference from the port source, so it is called out in
`docs/PORTING_MATRIX.md` and each of the three has a test.

Worth remembering *why* upstream's version was dangerous: a typo in a provider id sent the user's
audio to a provider they never chose, using a credential they had configured for something else.

### Deviations from the approved plan

- **Parity gate landed in commit 2, not commit 7.** A manifest without a checker is just a
  claim, and shipping the claim five commits before the check felt wrong.
- **Created 4 crates, not 13.** The brief asks for vertical slices over broad unfinished
  scaffolding, so the remaining crates are listed as comments in the workspace manifest and get
  created by the commit that gives them content.
- **Added an unplanned `.gitattributes` commit** (`8065e71`). `core.autocrlf=true` on this
  machine meant a fresh clone would check the generated baseline out as CRLF, while the generator
  emits LF — so `--check` would have failed on a clean tree for no real reason. Verified by
  deleting the file and re-checking it out.

### Corrections made along the way

- Told the user the baseline-vs-`main` delta was nil, based on a GitHub compare page that had
  actually failed to render. Real position: `858e824` is **not in the local clone at all**; the
  fork point is `4d1a6eaf` (2026-08-20) and the pinned baseline is ~3 commits ahead of it. None
  of the three touch providers or the registry, so parity against `c4000db9` is equivalent.
- First Electron check was wrong — it looked for *any* `electron` process on the machine and
  found three, which turned out to be the upstream OpenWhispr checkout running. Re-verified
  properly via the dependency tree, `node_modules`, and the binary format.
- `docs/ARCHITECTURE.md` initially claimed a build script emits both Rust structs and TS types.
  That is not what was built (Rust uses `include_str!` + serde; only TS is generated). Corrected
  the doc rather than leaving it overstating.

### Open decisions

- **whisper.cpp source.** Upstream pins `OpenWhispr/whisper.cpp` tag `0.0.8` — a vendor org, now
  blocked by the scanner. Options: upstream `ggml-org/whisper.cpp` at a pinned tag, or a fork
  under `axelalbertkarlsson/`. Upstream's *reason* for pinning is sound (a bump must not change
  transcription output between releases), so keep the pinning and change only the org.
  Needed before Phase 2.
- **AEC helper + five Windows native helpers** currently come from
  `OpenWhispr/openwhispr` release assets. Source is in-repo and MIT, so this is a CI build-and-
  publish job rather than a rewrite. Needed before Phase 4.
- **`nircmd`** is fetched from `nirsoft.net` with no version pin and no hash. It is only the
  third-tier Windows paste fallback behind `windows-fast-paste.exe`; leaning toward dropping it
  rather than pinning it.
