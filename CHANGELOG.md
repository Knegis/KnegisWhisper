# Changelog

User-facing changes are recorded here. Published release notes identify the exact
version, supported platforms, installation requirements and known limitations.

## Unreleased

No installer release is claimed by this entry. See
[Releases](https://github.com/Knegis/KnegisWhisper/releases) for published builds.

- On Windows, dictation with a Parakeet model answers sooner. The model loads
  while you speak and stays loaded for five minutes after the last dictation,
  which takes about 720 MB of memory. With six seconds of speech, the wait went
  from about 3 seconds to 0.4 on the computer it was measured on (KNEG-791).
- Opening the model list or starting a meeting no longer reads every installed
  Whisper model from start to end. A model is checked again when its size or
  date has changed, and always when you press Install (KNEG-767).
- On Windows, dictation can paste text while preserving supported screenshot
  formats. If insertion fails, copy the transcript even when history is off.
  Temporary copies last until dismissal or app exit.
- Stop ends audio capture before waiting for notes to save. Interrupted
  recordings and incomplete work are easier to find in Activity. Editors
  keep newer changes when a save is delayed or another window edits the note.
- Change the spoken language during a meeting with multilingual local
  Whisper. With retained audio, run transcription again in Notes and review
  the new transcript before replacing the old one.
- Check meeting decisions and next steps against their sources. Folder
  sharing now starts with summaries and previews the included content.
- Try the guided local setup, check processing destinations under Privacy
  and use Local only for speech, cleanup and summaries. Home offers shortcuts
  to recent work. Dictation remains the initial view.
- The header and Notes search fields match nearby buttons and keep the
  existing motion. Reduced motion also keeps menus and transcripts usable.

- A model or tool can take as long to download as your connection needs. Before, every download was
  cut off after five minutes, so the larger models could not be installed on an ordinary connection.
  A download that receives nothing for two minutes stops and says so (KNEG-731).
- Quitting or a crash during a model download no longer leaves the unfinished file, up to 20 GB, on
  the disk for good. The next start removes it, and also what an earlier version left in the same
  folder. An unfinished Parakeet or Nemotron model goes when you install that model again
  (KNEG-743).
- Uninstalling from Windows' list of installed apps finishes. In v0.2.0 it removed the application,
  then stopped with an error and left the entry and the shortcuts. If that happened to you, start
  `uninstall.exe` in the folder where KnegisWhisper was installed, normally
  `C:\Program Files\KnegisWhisper`. If you want to keep using KnegisWhisper, install this version
  over it instead (KNEG-732).
- Setup no longer installs into a folder that ordinary users can change, because a program there can
  be replaced. If your earlier version is in one, Setup says how to go on. The old program then
  stays in its folder until you delete it.
- On Windows, a meeting goes on recording the other participants when Windows changes its default
  sound output, for instance to headphones you connect. Before, it only recorded the output that was
  the default at the start, and nothing said so (KNEG-733).
- On Windows, a meeting also records the output that Windows uses for calls, when that is another
  one than the default. Before, the other participants were missing from such a call. A call on any
  other output, chosen by name in the call app, is still not recorded. But when no sound has come
  from the others for about two minutes, Meetings and the meeting window now say so, and Meetings
  says what to do. If the same sound plays on both outputs, it is in the recording twice. This hasn't
  been tried with real devices (KNEG-752).
- A long dictation or import sent to OpenAI's GPT-4o Transcribe or GPT-4o Mini Transcribe is no
  longer cut off at the model's limit. These models stop writing after about 8 to 10 minutes of
  speech without saying so, and the text was saved as complete. They now get about four minutes at
  a time, and an answer that still reaches the limit is asked for again in smaller parts. This
  hasn't been tried with a real key (KNEG-734).
- Cleanup and summaries on this computer work with models that reason before they answer, such as
  Qwen3.5 9B, the first one offered. They are now asked to answer at once. GPT-OSS 20B and LFM2.5
  8B MoE can't do that, so they get room to reason first. Before, the reasoning used up the reply:
  the dictation was inserted as you said it after a long wait, and a summary could fail. Only
  cleanup with two small Qwen models has been tried, and not in the application itself (KNEG-735).
- When a meeting's audio can't be saved, the meeting window and Meetings say so at once. If the
  disk is full, freeing space is enough: saving goes on by itself, and they say how much is
  missing. A meeting also warns when the disk has room for less than an hour more, and doesn't
  start with room for less than five minutes (KNEG-736).
- On a Windows account whose folder name has a letter such as å, ä or ö, models are now in a
  private folder instead of one that all accounts share. Press **Install** once more for each. A
  Whisper or text model from 0.2.0 is then checked and copied instead of downloaded again. The old
  files stay in `%ProgramData%\KnegisWhisper\cache\models`, because other accounts may use them.
  Delete them only when no account on the computer needs them. One that ends in `.partial` is an
  unfinished download, and can go when nobody is downloading. If the private folder can't be used,
  the application still opens, and says why when a local model is needed. Speaker labels, which
  always failed on such an account, now work there too (KNEG-737).
- Live captions from Deepgram no longer stop after 10,000 messages. In a long meeting they could
  end for good, and nothing on screen said so (KNEG-745).
- After you copy a file in Explorer, dictation types the text directly and leaves the file on the
  clipboard. The same goes for other content that is neither text nor a picture. In v0.2.0 the
  dictated text took the file's place there. Text with line breaks can't be typed this way, so it
  is kept for copying. This hasn't been tried in the application itself (KNEG-740).
- On Windows, only your account, the system and this computer's administrators can open an exported
  transcript or summary. A USB stick formatted as FAT32 or exFAT can't store that limit, and a
  network share may not know your account. A file saved there gets the access of the folder you
  choose. This hasn't been tried with a real stick, or a share on another computer (KNEG-741).
- While KnegisWhisper runs, other programs can rename files that are directly in your home folder.
  Before, Windows refused that until you quit (KNEG-741).
- A recording, video or OpenWhispr database you choose for import is kept open, so that the file
  imported is the one you chose. It is closed when it has been imported, when you choose another,
  when you leave the page, or when you close the window while nothing is being imported. Until then
  a USB stick it is on can't be ejected. This hasn't been tried with a real one (KNEG-742).
- A long transcript is shown a page at a time, with **Previous** and **Next** above it. **Find**
  still searches all of it, and turns to the page the match is on (KNEG-744).
- A dictation whose transcription fails is no longer lost. The recording stays in memory and the
  window offers **Try again** and **Discard**, also after you change service or key. Quitting still
  loses it (KNEG-706).
- A dictation longer than 13 minutes works with services that refuse larger uploads. It is sent in
  parts, cut in the pauses (KNEG-706).
- The shortcut works after the screen was locked with Win+L, or after an administrator prompt.
  Before, it could do nothing until a certain key was pressed again (KNEG-705).
- Cleanup never replaces a dictation with half of it. When the text service stops early, the
  original transcript is used (KNEG-707).
- A microphone or system audio that disappears while recording is reported: on the floating
  microphone, in Meetings, in the note and in the history. A meeting keeps recording the other
  source (KNEG-708).
- On Windows, the folder with your notes and recordings is limited to your account, the system and
  this computer's administrators at each start. If that isn't possible, the window says so
  (KNEG-709).
- Clear history, deleting a dictation, Delete forever and Forget voice remove the text from the
  database file too, and remove the copies made before an upgrade. Those copies are otherwise
  removed after 14 days. SQLite can still leave a copy of a deleted line in an unused part of the
  file (KNEG-751). The first start rewrites the database once, which can take a moment with a large
  one. The database moves to version 31, which older builds cannot open (KNEG-710, KNEG-711).
- Audio left on the disk by a crash is removed at the next start (KNEG-712). A temporary file or
  an unfinished folder import that can't be removed no longer keeps the application from opening
  (KNEG-713, KNEG-714).
- Parakeet handles long recordings, five minutes at a time. It used to crash at 15 minutes. It no
  longer opens a console window, and a run that hangs is stopped (KNEG-723).
- A meeting with captions from a cloud service gets its final transcript from the local model also
  when that model wasn't running. The same goes for **Recover** (KNEG-722).
- Transcription with xAI uses the address and form xAI documents (KNEG-715). Live captions from
  Deepgram stay connected while nothing plays or the meeting is paused (KNEG-716). Neither has
  been tried with a real key.
- An internal error in one task no longer closes the whole application. A meeting whose recorder
  fails keeps what it had (KNEG-717).
- Adding or changing a dictionary word, a speaker name or the Local only choice waits for another
  write to finish. Before, it could fail at once with "database is locked" (KNEG-720).
- With the floating microphone off, a dictation that fails now says why in the dictation box for a
  few seconds. The box also stays while the text is being written (KNEG-721).
- Cleanup with the local model works after a pause too. The model starts when you start dictating.
  If it isn't ready within ten seconds, the text is inserted as you said it (KNEG-724).
- **This computer** can be chosen for cleanup as soon as a text model is installed, and the
  installed models come first in the list. Before, the choice was greyed out, and Dictation said
  that Tidy up needed setup, whenever the model wasn't running (KNEG-747).
- Cleanup saves the model its menu shows. Before, a change of provider kept the old provider's
  model, and cleanup could quietly do nothing. If you use cleanup, check the model in the menu once
  and press **Turn cleanup on**. With **This computer**, choose one that is installed: 0.2.0 could
  save one that isn't (KNEG-747).
- When the computer sleeps during a meeting, the message says so. The meeting still ends there, and
  what was recorded before is kept (KNEG-725).
- Search finds words that begin with what you type, so "budget" finds "budgeten". Exported files
  keep å, ä and ö in their names. Settings show the model a service really uses (KNEG-726).
- A dictation keeps at most 30 minutes. One that runs longer now says so: on the floating
  microphone, on Dictation and in its history row, only the first 30 minutes were kept. Before, the
  rest was dropped and only the log said so. Finishing a dictation with a button now shows its
  result on Dictation, as the shortcut always has.
- KnegisWhisper can start when you sign in. The switch is under Settings > Shortcuts, off until you
  turn it on, and shows what the system will actually do. The ability was built in from the start,
  but nothing turned it on.
- Local transcription and speaker labels use more of the processor. Whisper and Parakeet get one
  thread per core, up to eight, where they used four and two. Speaker labels get up to four, where
  they used one; more measured no faster. On an 8-core laptop, whisper was about 1.2 to 1.5 times
  faster, Parakeet about 1.6 times and speaker labels twice as fast, with the same text and
  speaker turns.
- OpenAI shuts down GPT-5 Mini and GPT-5 Nano on 11 December 2026, and shut down GPT-4.1 Nano on
  23 October. They are no longer offered for cleanup and summaries. GPT-6.1 Terra and GPT-6 Luna,
  the replacements OpenAI names, are offered instead. A cleanup or summary setting saved with one
  of the three moves to its replacement the next time the application starts. Before, cleanup
  set to one of them would type every dictation as transcribed without saying why.
- The same goes for six more models that are shut down or soon will be: GPT-4.1 and GPT-4.1 Mini
  (14 January 2027), Claude Sonnet 4.5 (30 November 2026), Claude Opus 4.5 (22 January 2027), and
  Groq's Compound and Compound Mini (21 September 2026). A saved setting moves to GPT-6 Luna, Claude
  Sonnet 4.6, Claude Opus 4.8, GPT-OSS 120B and GPT-OSS 20B in that order. The two on Groq always
  reason before they answer, so cleanup asks them for less of it and leaves room. None of the
  replacements has been tried with a real key.
- Speech goes nowhere until you have chosen a speech service. Before, it went to OpenAI if an
  OpenAI key was saved, also when you had saved that key for summaries only. If your history shows
  that you dictate through OpenAI, or you have imported a file through it, it stays chosen. If not,
  for instance because history is off, choose a service under Settings > Transcription. **Stop and
  use a provider instead** no longer leaves dictation without a service when none was chosen. History
  imported from OpenWhispr doesn't count as a choice. The database moves to version 32, which older
  builds cannot open.
- A meeting recording that lost audio because a write to disk failed, a full disk for instance,
  says so: the note says how much is missing and why, and so does Meetings when it stops. Before,
  it was saved as though whole (KNEG-603).
- A meeting no longer gets a second note when the application closes just as Stop attaches its
  recording. When the recording can't be attached, the note keeps what was saved when the meeting
  stopped, and **Recover** finishes that same note (KNEG-599). That now also holds for a meeting
  with nothing to save before its whole recording is transcribed. Until **Recover** is pressed,
  such a note has no summary or speaker labels (KNEG-625).
- Importing a database works while the application it belongs to is writing to it (KNEG-703).
- Renaming a speaker marks the note's summary out of date, as changing its people does. A summary
  could keep the old name and read as current. The database moves to version 23, which older
  builds cannot open (KNEG-605).
- **Quit** in the tray saves a note edit still waiting to save. If saving it failed, it asks, as
  switching page does, whether to save it again, discard it, or stay. Before, it quit and the edit
  was lost (KNEG-597).
- Transcript exports keep when each line ends: the last subtitle no longer stops after 3 seconds,
  and JSON durations are no longer short (KNEG-606).
- The local API's note search says whether more notes matched than it returned (KNEG-600).
- A meeting recorded with system audio on while nothing plays through the speakers writes the
  microphone to disk as it goes. Before, all of it waited in memory until Stop, so a crash left
  an empty recording, and sound that started later in the meeting was placed at its beginning.
  Now a crash loses at most the last second, and later sound lands when it started (KNEG-586).
- A note edit that failed to save is no longer lost when you switch page. The switch asks
  whether to save it again, discard it, or stay. The dialog Settings already used for this is
  now titled **Unsaved changes** (KNEG-587).
- The local API's notes and transcriptions lists say whether more records follow at the largest
  page, 500. A client asking for 500 at a time could stop one record short, and the
  transcriptions list now gives the cursor to the rest (KNEG-588).
- Search by meaning shows the time of the line it found. It builds its index reading each
  transcript once, not once for every 32 lines, and its clean-up doesn't make other saves wait
  (KNEG-589, KNEG-590, KNEG-738).
- Search by meaning: with it turned on under Settings > Local text models, the title bar's search
  also lists the transcript lines closest in meaning to what you type, in Swedish, English and other
  languages. Off by default; it needs a 635 MB model you install, runs on this computer and sends
  nothing. The database moves to version 22 (KNEG-73).
- A meeting's transcript sections can be named by topic, from its summary, instead of by time.
  Summaries made from now on name the topics; an edited or out-of-date summary keeps the time
  sections. The database moves to version 21, which older builds cannot open (KNEG-449).
- While a meeting is recorded, **Take notes** on the Meetings page brings the meeting window forward
  on your notes, with the keyboard in them. Notes are still typed in that one window (KNEG-369).
- The icons in the note editor's toolbar, link preview, table handles and image block can be seen:
  they were drawn at about 1.2:1 against their background (KNEG-521).
- Text fields have a visible edge at rest, at least 3:1 against what is around them; before, a
  field was a faint fill that was hard to find. In light mode the words still being heard in a
  meeting are drawn in a darker gradient that stays readable (KNEG-511).
- A note's menu says **Move to Trash**, which is what it does; it said Delete. The app now says
  "this computer" throughout, and uses British spelling in what it shows (Minimise, recognise,
  summarise) (KNEG-577).
- On Meetings, recordings with no note wait behind Review however few there are, so the row is
  one line. One to three used to be listed open (KNEG-575).
- The setup card on Dictation stays after a first try that failed. Before, any history row ended
  it, so a person whose first dictation failed lost the guide when they needed it most (KNEG-329).
- Dictation no longer types or saves `[BLANK_AUDIO]` when the local model hears no words. The
  Dictation page says "Nothing was heard, so nothing was inserted." and no history row is
  written (KNEG-576).
- Select transcript lines and choose **Change speaker** or press Shift+F2 to correct
  a speaker, add someone new, or merge two labels. Search and exports use the correction.
  Existing summaries show when they are out of date. **Use the detected speaker**
  restores the previous attribution (KNEG-578).
- Search finds what a named speaker said: a speaker's name, alone or with a word, opens the
  note at their line, and the result says who (KNEG-538).
- The live transcript of a meeting on the local windowed model no longer repeats the words
  two windows share. It shows rows that grow, not one row per window (KNEG-542).
- A meeting's note is saved when the meeting is stopped, before its recording is transcribed
  whole and before its speakers are analysed, so a crash or a quit during either no longer
  leaves a meeting with no note. The note first holds what was typed and the transcript from
  during the meeting. If KnegisWhisper closed before the whole transcript was in, Recover
  under Meetings puts it into the same note. A failure during speaker labels shows on the
  note, with Retry speaker labels or Continue without speaker labels (KNEG-562).
- Quit from the tray asks before ending a meeting that is being recorded or saved, and can
  quit once the meeting is saved. Quitting no longer deletes the recording of a meeting in
  progress (KNEG-563).
- Starting KnegisWhisper a second time shows the copy that is already running (KNEG-564).
- Clear history, Disconnect under Calendar and Forget voice ask before they delete anything,
  and say what is deleted. Each used to run on one press (KNEG-577).
- Closing Share folder just after a narrower window hid the list puts keyboard focus on Show
  list. It used to fall to the page a moment later (KNEG-579).
- The same holds wherever the Notes list is hidden while the keyboard is in it, or in a
  question or menu opened from it: focus goes to Show list, not to the page (KNEG-581).
- Search fields, the note title and other text fields no longer draw a blue ring when clicked.
  They show focus by lifting to white. Buttons and checkboxes keep the ring for keyboard use.
- Speaker labels can be installed again. The English speaker model's download address had
  started serving a different file, which the install rightly refused; it now downloads the
  original file from a fixed address. The model itself is unchanged (KNEG-546).
- Quitting while a dictation is being transcribed or inserted waits up to ten seconds for it
  to finish, so the text is inserted and kept in history. A dictation still being recorded
  when you quit is dropped, as before (KNEG-568).
- If KnegisWhisper cannot start, Windows now shows a message saying why and where the log
  file is. Before, the application simply did not open (KNEG-570).
- On Windows, local model servers end when KnegisWhisper quits. They used to keep running,
  holding their models in memory, until the next launch (KNEG-569).
- The first time KnegisWhisper opens, Dictation shows three setup steps: where speech becomes
  text, a microphone check, and a first try. Nothing is downloaded or sent unless you choose it,
  and Skip setup closes it for good. Dictation no longer reads as ready while it is set to a
  cloud service with no key (KNEG-329).
- A key for a cloud service is entered where the service is chosen, under Transcription,
  Meeting settings and Cleanup & summaries. It was only possible on the Providers page
  (KNEG-572).
- Settings lists what can be used. Shortcuts shows the actions that work; unbuilt actions,
  endpoints and company accounts are no longer listed unless you have already set one up
  (KNEG-571).
- Speech and text models are listed as Installed, then Recommended, then all the others behind
  a fold; the text models can be searched (KNEG-573).
- Meetings: Start recording is back in view at the default window size. Recordings that never
  became a note are one row at the top of Recent, and each can be deleted as well as recovered
  (KNEG-575).
- Technical details about how meetings are detected moved from Meeting settings to Diagnostics
  (KNEG-574).
- The OpenWhispr import lists the tables it did not copy, with row counts, and how many rows
  it passed over because they were deleted in OpenWhispr. Its description no longer says the
  source file is never touched: the import only reads your data and changes none of it, but
  SQLite may update a small index file beside the database (KNEG-507).

## 0.2.0 — 2026-11-13

The second Windows x64 preview.

- Connect Google Calendar or Outlook (Outlook.com, Hotmail and Microsoft 365) in
  Settings > Calendar. Builds that carry KnegisWhisper's own sign-in clients connect in
  one click. Any build can use a custom client under Advanced. A calendar syncs a
  bounded snapshot when you press Sync now, and when Meetings opens, at most once per
  5 minutes per provider. It never syncs at launch (KNEG-328, KNEG-551 to KNEG-555).
- Meetings lists upcoming events from the local calendar copy. A recording can be
  linked to the calendar event it was made in. The link is chosen at Start and can be
  changed or removed while recording. Overlapping events are offered, never guessed
  (KNEG-366).
- A personal Google account and a personal Outlook.com account have connected and synced
  in a development build. Outlook sign-ins are longer than one Windows credential entry can
  hold, so they are split across several entries; before this, Outlook Connect failed with
  "Could not save or read calendar data" (KNEG-559). Work or school Microsoft accounts may
  need an administrator to approve KnegisWhisper first. See the known limitations.
- Check GitHub once a day for a newer KnegisWhisper release and offer to open its release page. Turn it off with Check for updates automatically in Settings > Diagnostics. Nothing is downloaded or installed, prereleases count, and the check no longer needs an updater signing key (KNEG-558).
- A new Windows uninstall helper offers two choices, both unchecked: delete your own
  KnegisWhisper data, and delete shared downloads and temporary audio for all users.
  Upgrades and silent uninstalls keep all data. Its acceptance on a disposable machine
  is still pending (KNEG-545).
- Draw the remaining fields, dropdown lists and dialogs in the new style (KNEG-549, KNEG-520).

- Align settings labels and fields, use consistent control sizes and readable form values, keep company-account labels and hints visible, and show filled actions in the unsaved-settings dialog (KNEG-550).

- Keep scratch audio in a verified private directory for each user and profile, including accounts whose names contain non-ASCII characters.

- Bind custom server keys to their configured server addresses. Existing custom keys must be re-entered in Settings > Providers; changing a server address also requires re-entering the key.

- Escape terminal control characters when displaying notes and transcripts in the CLI; preserve original content in pipes and exported files.

- Reject import paths that were not selected in the file picker before accessing their filesystem.

- Keep opening imported notes responsive when participant fields contain long runs of whitespace.

- Reject malformed Corti environment settings before sending credentials or opening a connection.

- Use Ndot-57 for compact labels and dates, keeping Doto for the meeting clock and other large numeric displays.

- Keep a page-shaped loading layout when opening Dictation or Meetings, with a brief fade and reduced-motion support (KNEG-547).

- Return to the original task or note when closing Settings, while protecting unsaved changes (KNEG-548).

- Write release checksums with portable LF line endings (KNEG-536).
- Keep the library toggle clear of the narrow transcript header (KNEG-515).
- Bundle generated dependency notices and verify their freshness in CI (KNEG-533).
- Install speech and segmentation models from verified fixed-commit mirrors,
  preserving existing model weights and installed layouts (KNEG-532).

## 0.1.1 — 2026-11-09

The first Windows x64 preview. `v0.1.0` was tagged and built as a draft but never
published; this version replaces it.

- Product-focused README, first-use guides and contribution templates.
- A Windows x64 preview release process with version checks, checksums and draft review.
- Parakeet TDT 0.6B installs from its current upstream download, which was rebuilt
  on 2026-11-07. The unpublished `v0.1.0` build expected the old file and refused it.
- Scrollbars are a slim rounded handle with no arrows, and stay inside the rounded
  note and Settings sheets.
- The note editor's add and drag icons are centred in their highlight and stay
  visible when pointed at.
- Settings > Meetings has a Known voices section, for recognising remembered
  participants after a meeting. It is Windows-only and can't be switched on in this
  version: its matching hasn't been validated on labelled recordings yet.
- Upgrading deletes the per-meeting voice samples an OpenWhispr import copied in,
  and the import no longer copies them. Voice profiles and names saved in notes are
  kept.
