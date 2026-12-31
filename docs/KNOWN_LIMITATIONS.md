# Known limitations

KnegisWhisper is in early development. Read the notes attached to the exact release
you install; source builds can contain changes that are not released yet.

## Windows installer

The installer targets Windows 11 x64. It is unsigned and may display an
unknown-publisher or Windows reputation warning. Verify the published SHA-256
checksum before running it. The current installer requires administrator rights.
Transcription binaries and models are downloaded separately through the app.
v0.1.1 and v0.2.0 were both published before their installation and upgrade checks on a
clean machine were run, so those checks are still to come.

There is no automatic update installation and no updater signing. v0.2.0 and later
run an automatic check once a day and link to a newer release page. The switch is
"Check for updates automatically" on Settings > Diagnostics, on by default.
The check downloads and installs nothing. It needs a public repository, which this
is (checked 16 November 2026); no installed v0.2.0 has run a check against it yet.
v0.1.1 still reports "Update checking is not securely configured". Those users
must download v0.2.0 by hand.

The published v0.1.1 uninstaller's **Delete app data** checkbox misses the main
notes/recordings folder and saved credentials. v0.2.0 implements separate
personal and shared cleanup options, but their disposable-machine acceptance
matrix is pending ([KNEG-545](https://linear.app/axelalbertkarlsson/issue/KNEG-545)). Read
[what is retained and how to remove it](GETTING_STARTED.md#uninstall-on-windows)
before uninstalling. Published-installer verification remains pending under KNEG-534;
fixture tests and a new installer build do not establish that result.

Uninstalling v0.2.0 from Windows' list of installed apps removes the application,
then stops with an error and leaves the entry and the shortcuts.
[How to finish it](GETTING_STARTED.md#uninstall-on-windows).

## Audio and models

- Parakeet gets a long recording five minutes at a time, because one run
  crashed at 15 minutes ([the measured findings](PARAKEET_BENCHMARK.md)). A cut
  falls in the quietest moment of the last half minute. If nobody pauses there,
  a word at the cut can be misheard.
- OpenAI's GPT-4o Transcribe and GPT-4o Mini Transcribe get a long recording
  about four minutes at a time, because one answer from them holds only about 8
  to 10 minutes of speech. It is cut in the same way. People report that these
  models can also stop at a pause, or invent words where nobody speaks. Nothing
  in the answer shows that, so such a text is saved as complete. None of this
  has been tried with a real key (KNEG-734).
- A microphone that disappears while recording is reported, but not opened
  again. Start a new recording to use it (KNEG-708). On macOS and Linux a
  dictation may not notice it. A meeting does, once nothing has come from it for
  about five seconds. On Windows, a default sound output that a meeting can't
  record is reported too, and opened again as soon as that works. The note says
  at about what times it was missing.
- On Windows, a meeting records the sound output that is the default in Windows,
  and goes on with the new one when the default changes (KNEG-733). About a
  second of the others can be missing at the change, more if the new device is
  slow to open. The earlier output goes on being recorded as well, until the
  meeting ends. If it is reset or disconnected, it is opened again once it is
  back. Windows can have another default output for calls, as it can after you
  connect a headset. That one is recorded in the same way, from about a second
  after the start, but if it can't be opened, only the log says so (KNEG-752).
  Sound that plays on two recorded outputs at once is in the recording twice, for
  instance with a virtual mixer that plays on into your headset. That can't be
  turned off. A call on any other output, chosen by name in the call app, isn't recorded. You
  can tell by the level called "others" on Meetings: it doesn't move while they
  talk. After about two minutes without any sound from the computer, Meetings
  and the meeting window say that too. They can't when something else plays, such
  as music. Choose the default output in the call app, or make the call's output
  the default in Windows, also during the meeting, and it is recorded from then
  on. A meeting that starts without a sound output, or with one that doesn't answer
  within about eight seconds, records only the microphone until it ends. On Linux,
  neither a changed default nor an output that disappears is noticed. None of
  this has been tried with real devices.
- When the disk fills during a meeting, saving resumes once there is room. What
  was said in between is lost, and the captions don't come back for that meeting
  (KNEG-736).
- A dictation that failed to transcribe is kept in memory for another try, so
  quitting loses it (KNEG-706).
- While the clipboard holds a copied file, or a picture that can't be put back,
  dictation on Windows types the text instead of pasting it. Text with line
  breaks isn't typed, because that could send a message. Neither is text of more
  than about 16,000 characters, or any text while Ctrl, Alt, Shift or the Windows
  key is held down. It is kept for copying. Once you have copied it, dictation
  pastes again. If the cursor isn't in a text field, the other program can take
  typed letters as shortcuts.
- GPT-OSS 20B and LFM2.5 8B MoE always reason before they answer, so cleanup and
  summaries on this computer take longer with them. A dictation can wait a minute
  or more for its text. Until then you can't cancel it or start another, and
  quitting can lose it. If the reasoning runs too long, the dictation is inserted
  as you said it, and a summary stops with a message. LFM2 2.6B sometimes reasons
  first as well, according to its maker. A dictation is then inserted as you said
  it (KNEG-735).
- Replay seeks use available segment timings. Recordings without those timings
  can have only a whole-recording playback cue.
- A meeting's note is saved at Stop with what you typed and the captions from during the meeting,
  and gets its final transcript once the whole recording is transcribed. A meeting with neither
  gets its note only then. If the application ends before there is a note, the recording and any
  typed notes stay in the `meetings` folder, the window says so on its next launch, and Meetings
  offers **Recover**. If it ends later, before the final transcript, the note says that **Recover**
  gives it that. Speaker labels are added last, so a failure there costs only the labels. Quit from
  the tray asks before ending a meeting that is being recorded or saved. None of this has been tried
  by ending the real application mid-meeting; see
  [interrupted meeting recovery](KNEG_316_MEETING_RECOVERY.md).
- With system audio on, a meeting's recording counts a second in which the speakers delivered
  nothing as silence, and places sound that starts later where it started (KNEG-586). If
  Windows stops delivering system audio for a second or more while something *is* playing (a
  stall, not silence), the rest of that sound is recorded up to a second late. This is tested
  on synthetic audio only; neither case has been recorded on real hardware.
- Google Calendar and Outlook offer app-owned one-click Connect or an Advanced custom client
  and bounded snapshot sync. On 2026-11-13 a development build carrying the app-owned values
  connected a personal Google account and a personal Outlook.com account and synced them; no
  release build has been tried. While the Google sign-in is in testing, only accounts added as
  test users can connect Google, and Google ends their sign-in after 7 days. A Microsoft 365
  work account may need its administrator's approval: the owner's work tenant required it.
  Meetings Upcoming/event picker and recording links are built and fixture-tested, still
  unverified against real accounts.
  See [the owner runbook](CALENDAR_PROVIDER_SETUP.md).
- If a meeting's whole-recording pass fails (with no local model installed, for instance), the
  note keeps the running transcript from during the meeting and says so; the note saved at Stop,
  before that pass finishes, holds the same text. For OpenAI, AssemblyAI
  and Deepgram that is one row per utterance: the provider's final text where it sent one,
  otherwise the last text heard, so an utterance still being spoken at Stop is kept once.
  Each row is placed by the provider's own utterance ID. A caption that arrives without that ID is
  shown live but not kept when its capture's other captions had one, and counts as a stretch that
  may be missing. A capture whose captions never carry an ID keeps its finals in order instead.
  The ID fields are read from each provider's documentation and fixtures; none has been checked
  against a live meeting.
- Cloud providers, speaker identification and meeting
  detection have different validation coverage. See [platform support](PLATFORM_SUPPORT.md)
  and [the engineering status reference](ENGINEERING_STATUS.md).
- Local audio/video import is supported. URL import is disabled.
- A model download that breaks off starts from the beginning the next time. That can also happen
  when the computer goes to sleep, so keep it awake during a large download. A download that is
  running can only be stopped by quitting. The next start then frees the disk space, except for
  Parakeet, Nemotron, Pyannote Segmentation and tools such as ffmpeg, where installing the same
  one again does.
- Installing the speech engine again stops it until the new one has been downloaded. A dictation
  with a Whisper model waits for that, at most five minutes, and is then kept for another try. A
  meeting with such a model doesn't start meanwhile. A meeting that is being saved, **Recover** and
  an import wait until it is there, however long that takes.

## Platforms and privacy

Windows is the primary hands-on validation platform. macOS and Linux source builds
are available for development, with capability-specific limits; they are not part
of the first downloadable release.

Local transcription does not imply local cleanup or summaries: selecting a cloud
provider for either sends the relevant text to that provider. Model downloads and
opt-in integrations also use the network. See [network purposes](NETWORK_BOUNDARY.md).

On Windows, an export can be opened only by your account, the system and this
computer's administrators. If you save one on an external drive formatted as NTFS
and connect it to another computer, it may open only for an administrator there. A
drive formatted as FAT32 or exFAT, as most USB sticks are, and a network share get
no such limit: the file has the access of the folder it is in. None of this has
been tried with a real drive, or a share on another computer (KNEG-741).

Deleting something for good removes its text from the database file, but SQLite can
leave a copy of a deleted line in an unused part of it (KNEG-751). The drive itself
isn't overwritten, so only disk encryption protects against somebody who reads the
raw drive.

Translation, standalone chat/voice agents and Apple Calendar are not available. Search by
meaning is available, off by default, and needs a 635 MB model installed under Settings > Local
text models; its ranking has been measured on a handful of questions, not on real meetings. Do not infer support from another project's feature list.

Release readiness is tracked in [KNEG-43](https://linear.app/axelalbertkarlsson/issue/KNEG-43).
