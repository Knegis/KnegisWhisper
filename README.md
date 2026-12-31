<div align="center">

<img src="docs/assets/mark.svg" width="80" alt="KnegisWhisper frog" />

# KnegisWhisper

### Your voice. Your notes. Your machine.

Dictate into your apps, transcribe meetings, and turn recordings into searchable notes.
Run speech models locally or connect your own provider.

[**Get started**](https://github.com/Knegis/KnegisWhisper/releases/tag/v0.2.0) · [Documentation](docs/README.md) · [Contribute](CONTRIBUTING.md) · [Report a bug](https://github.com/Knegis/KnegisWhisper/issues/new/choose)

</div>

[![KnegisWhisper product introduction: dictation, meetings and notes](docs/assets/intro-preview.gif)](https://github.com/Knegis/KnegisWhisper/releases/download/v0.1.1/knegiswhisper-intro.mp4)

*Native Windows development build, with fictional example content.
[Intro video and production notes](docs/INTRO_VIDEO.md).*

## Speak. Capture. Keep.

- **Dictate into your apps.** Use a configurable shortcut to turn speech into text where your cursor is.
- **Capture meetings.** Each meeting is saved with its recording and transcript, ready to replay and search later.
- **Make notes your own.** Edit Markdown, organize folders, search transcripts and export what you need.
- **Choose your processing.** Use local Whisper/Parakeet models or your own cloud-provider credentials.

<img src="docs/assets/notes.png" width="100%" alt="A fictional launch-planning note with its transcript open alongside it" />

## Get started

**Early development.** The newest Windows release, [v0.2.0](https://github.com/Knegis/KnegisWhisper/releases/tag/v0.2.0), is an unsigned
preview. It has not yet been through the installation checks on a clean machine.
You can also [run from source](docs/DEVELOPMENT.md#development).

For your first dictation, follow the three steps **Dictation** shows the first time it opens:

1. Choose where speech becomes text: install a model that runs on this computer, or add a key for a cloud service and choose it for dictation.
2. Test your microphone.
3. Focus another app, press the shortcut and speak.

The steps can be skipped. Everything in them is also under **Settings**.

[Follow the first-use guide](docs/GETTING_STARTED.md)

| Platform | Availability |
| --- | --- |
| Windows x64 | Primary development platform; unsigned [installer](https://github.com/Knegis/KnegisWhisper/releases/tag/v0.2.0) |
| macOS | Source builds; capability-specific limitations |
| Linux | Source builds; capability-specific limitations |

See [platform support](docs/PLATFORM_SUPPORT.md) and [known limitations](docs/KNOWN_LIMITATIONS.md).
The installer targets Windows 11 x64 and is unsigned. Models are downloaded separately.

## From a conversation to a useful note

Record a meeting or import a local audio/video file. It becomes a note that keeps the
recording, so you can replay it whenever you come back: press any line of the transcript to
hear it from there, or play only the lines you select. Write your own notes beside it, and
export the result when you need it elsewhere.

Turn on speaker labels in **Settings > Meetings** and the transcript shows who is speaking.
Name a speaker once and the name stays with that note. Add the people who were there, and
the **People** list in Notes shows every note each of them is on. Search covers every
transcript, so it brings you back to what was said in any earlier conversation.

Search also finds what a named speaker said. Type the name you gave a speaker, alone or with
a word, and the note opens at their line. A name belongs to the note it was given in: the same
person named differently in two notes is two names, and a speaker you never named can't be
found by name. Recognising the same voice across meetings (Known voices) is built but can't be
switched on yet. When it can, a voice it recognises is found by its name in later meetings too,
under the name the voice had when that meeting was saved.

<img src="docs/assets/meetings.png" width="100%" alt="The Meetings screen in the native Windows app" />

Optional cleanup and meeting summaries have their own model choices. Keep your
writing editable and choose which processing you want to enable.

## Local when you choose it

No KnegisWhisper account, subscription, telemetry or hosted backend.
Local transcription works offline after its runtime and model are installed.

Cloud transcription, cleanup and summaries send the relevant audio or text directly
to your configured provider. Provider charges may apply. Model downloads and opt-in
integrations also use the network. [See the network purposes](docs/NETWORK_BOUNDARY.md)

<img src="docs/assets/dictation.png" width="100%" alt="Dictation controls with a local Whisper route selected" />

## Built to work with your tools

An opt-in local API, CLI and MCP server let other tools work with the running app's
notes, recordings and transcription jobs.
[CLI and MCP setup](docs/CLI_MCP_SETUP.md)

## Help shape KnegisWhisper

Reproducible bug reports, focused fixes, documentation and product feedback are welcome.
Discuss substantial features and design changes before starting implementation.

[Contributing guide](CONTRIBUTING.md) · [Development setup](docs/DEVELOPMENT.md) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md)

## Acknowledgments and license

KnegisWhisper is built on open-source work. Thanks in particular to:

- [Tauri](https://tauri.app) for the desktop app, with [React](https://react.dev) and
  [Vite](https://vite.dev) for its interface.
- [Milkdown](https://milkdown.dev) for the note editor.
- [whisper.cpp](https://github.com/ggml-org/whisper.cpp) for local Whisper transcription,
  and [llama.cpp](https://github.com/ggml-org/llama.cpp) for local text models.
- [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) and [ONNX Runtime](https://onnxruntime.ai)
  for Parakeet transcription and speaker labels.
- [FFmpeg](https://ffmpeg.org) for audio and video import.
- [SQLite](https://sqlite.org) through [SQLx](https://github.com/launchbadge/sqlx) for
  local storage, and [cpal](https://github.com/RustAudio/cpal) for audio capture.
- [OpenWhispr](https://github.com/OpenWhispr/openwhispr) (MIT), which parts of
  KnegisWhisper are ported from.

[Silero VAD](https://github.com/snakers4/silero-vad) ships with the app to find speech
in long recordings. The models you download in Settings come from their authors:
OpenAI Whisper, KBLab's KB-Whisper, NVIDIA Parakeet and Nemotron, pyannote and
3D-Speaker for speaker labels, and the local text models listed there. Each keeps its
own license. The interface uses the Geist, Tiny5 and Doto fonts (SIL OFL 1.1).

KnegisWhisper is not affiliated with any of these projects. Licensed under [MIT](LICENSE).
See [NOTICE](NOTICE) for attribution and licenses.
