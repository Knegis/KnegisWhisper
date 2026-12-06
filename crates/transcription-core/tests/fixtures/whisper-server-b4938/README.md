# What the pinned whisper-server says when it hears nothing

Captured on 2026-12-05 for KNEG-576, so the `[BLANK_AUDIO]` handling in `src/local.rs` is tested
against the server's own answers and not only against bodies written from its source.

- **Server:** `whisper-server.exe` from the b4938 pin in `config/sidecars.json`, as the
  application installed it on the development machine (copied, not re-hashed against the
  archive), with `ggml-base.bin`.
- **Start arguments:** the ones `build_args` gives: `--host 127.0.0.1 --port <port>
  --language auto --max-len 1000`.
- **Request:** the multipart form `WhisperServer::request` sends: `file` (16 kHz mono 16-bit
  WAV), `language=auto`, `response_format` `json` or `verbose_json`, `entropy_thold=2.8`,
  `logprob_thold=-1.25`. Each file is the body as returned.

| Recording | `json` | `verbose_json` |
|---|---|---|
| `silence-3s`: 3 s of zeros | ` [BLANK_AUDIO]\n` | one row, ` [BLANK_AUDIO]`, 0.0-10.0 s, five word tokens ` [`, `BLANK`, `_`, `AUDIO`, `]` |
| `hum-5s`: a 50 Hz tone at about -40 dBFS | ` [BLANK_AUDIO]\n` | the same, 0.0-5.0 s |
| `noise-10s`: Gaussian noise, sigma 120 of 32768 | empty | no rows; detected language "nynorsk" |
| `speech-then-silence`: Windows SAPI saying "Hello. This is a short test of the dictation.", then 12 s of zeros | the sentence | one row, 0.0-4.0 s, no marker |

Two things these show that the hand-written bodies did not: the marker row's end can lie past
the recording's end (10.0 s for 3 s of audio), and a sentence followed by silence did not produce
a marker row at all on this model. Whether a larger model or real room tone does is not known.
