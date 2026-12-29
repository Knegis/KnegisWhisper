# Security

## Reporting

Follow the [root reporting policy](../SECURITY.md): report through GitHub private vulnerability
reporting, on the repository's **Security** tab. Do not file a public issue for an unfixed
vulnerability.

## Threat model

KnegisWhisper handles microphone audio, system audio, meeting transcripts, notes, and provider
credentials — all on the user's machine. The assets worth protecting are those credentials and
that content.

**In scope:** credential disclosure, unintended network egress, a malicious webview escaping its
capability set, path traversal through import or export, SSRF through URL import, and
unauthenticated access to the local API.

**Out of scope:** an attacker with administrator rights on the machine, or with the user's
unlocked OS credential store. We do not attempt to defend against the machine's owner, and we do
not hide from them.

## Credentials

Secrets live in the OS credential store — macOS Keychain, Windows Credential Manager, Linux
Secret Service — under the service name `com.knegis.knegiswhisper`. Never in
SQLite, never in `localStorage`, never in a `.env` file.

A secret that fits takes one entry per key. A Windows entry holds at most 1,280 characters
(2,560 bytes of UTF-16). On 2026-11-13 the first real Outlook.com connect was refused at that
limit, because a Microsoft grant holds two long tokens. So a longer secret is split
(`crates/security/src/split.rs`):
- its parts go in entries named `kw-part-…`;
- the key's own entry holds a manifest with the part count and a SHA-256 of the whole;
- parts are written first and the manifest last, so a failed write leaves the previous
  secret readable;
- a read joins the parts and checks the digest, so a missing or altered part is an error,
  never a different secret;
- a delete removes the parts before the manifest.

Part names stay inside the pattern the Windows uninstaller already cleans up. The split is
unit-tested against an in-memory store that enforces Windows' limit.

On Linux without a Secret Service provider, the app reports the limitation and requires the user
to opt into a documented fallback rather than silently degrading to a weaker store.

Routes carry a **key reference**, not a key. Route resolution is a pure function with no access
to credentials at all; only `crates/security` can resolve a reference, and only
`crates/network-policy` can transmit the result. A test never needs a real credential.

The shared `custom` key is a versioned vault record containing the secret and its
authorized HTTP(S) origins (scheme, host and effective port). When a user saves a
freshly entered key, a native dialog displays the configured Custom transcription,
cleanup and summary origins. Approval binds the key to that exact snapshot.
Cancellation preserves the existing vault record. Settings writes never extend that authority. Both chat
and batch transcription check the final request URL before sending anything.
Existing unbound keys require re-entry; they are never migrated using mutable
settings. A self-hosted chat server can still operate without a stored key, but a
locked vault or an origin mismatch fails the request. Paths on an authorized
origin may change without re-entry. Changing a scheme, host or port requires it.

Calendar OAuth tokens go to the OS credential store. The importer relocates upstream's
plaintext refresh tokens from SQLite and leaves only a slot reference. Google Calendar and
Outlook use PKCE clients: Advanced custom configuration takes precedence over app-owned build
values, then Missing. Microsoft's public client never carries a client secret.

Calendar sign-in keeps the loopback receiver available until it receives the pending
grant's callback path and state or its deadline expires. Linux sends the authorization
URL to the desktop portal over the session bus. A native dialog shows the account
returned by the provider before a first connection or an account replacement.

Automatic meeting links require an accepted invitation or an event the account organized.
An unanswered invitation remains available for explicit selection. A refresh supplies
the owner's response for older cached events. Summary requests carry attendee spellings
in the user message, and transcript evidence supplies the claims.

Google's desktop client secret is a **public build value**. Anyone with the binary can extract
it, so it cannot authenticate an installation or protect user data. Rust sends it only on token
and refresh grants, never in the authorization URL or to the frontend. The custom Google secret
lives only in credential-store slot `calendar-google-custom-client`. The app-owned value is
compiled into Rust, not stored in runtime settings or a `VITE_` variable.

`TokenBundle.client_id` binds each grant to its issuing client. Unbound or mismatched grants
require reconnecting. The durable `calendar.<provider>.cleanupRefs` list holds only credential
slot names whose deletion failed, never tokens. Disconnect deletes the connected account's rows
and slot, including imported slots; failed deletions remain retryable.

The callback checks `state` before handling `error`. Only allowlisted `CalendarProblem`
descriptions cross IPC; provider descriptions and HTTP bodies never leave Rust. Real-account
consent and refresh are unverified; see [the owner runbook](CALENDAR_PROVIDER_SETUP.md).

## Data on this computer

**Who can open it.** Notes, recordings, the database, models and helper programs are in one data
folder. On Windows it used to inherit its access from the folder above, and other software adds its
own accounts there. At every start the application now limits the folder to the current account,
SYSTEM and this computer's administrators, reads the result back and passes it on to what is
already inside (`restrict_profile` in `crates/security/src/private_directory.rs`, KNEG-709). If
that fails, for example on a drive without access lists, the application starts anyway and says so
in the window. macOS and Linux refuse to start instead. This does not cover the folder the
application is installed in, the webview's own folder, or an account that may change the folder
*above*: that account can't read the data folder but can move it aside.

**What is deleted.** Clearing dictation history, deleting one dictation and Delete forever remove
the rows and their indexed words in the same transaction. If an affected index cannot be cleaned,
the deletion fails and can be retried. Forget voice removes the profile and keeps the names already
in notes. After commit these operations try to empty the write-ahead log, remove pre-upgrade copies
and merge unrelated indexes (KNEG-710, KNEG-779). An open reader, an error or an exit can delay
those steps. Words you edit away can stay in a search index until a later permanent deletion.
SQLite can also leave a copy of a deleted line in an unused part of the file (KNEG-751). A database
from an earlier version is rewritten once, at its first start. Until then, text deleted earlier is
still in it. The drive itself is not overwritten. Disk encryption protects against somebody reading
the raw drive.

**Temporary audio.** Recordings prepared for a speech model are removed when the work ends. If the
application crashed first, the next start removes them, in today's folder and in the `audio` folder
that versions before 12 November 2026 used (KNEG-712).

## Network

Scratch audio uses a private directory created with restrictive permissions:
Unix mode 0700 and the current UID, or a protected Windows DACL for the current
user, System and Administrators. Existing insecure directories and links are
refused, never taken over. Windows ancestor handles remain pinned while native
tools write audio and logs. WAV staging uses exclusive creation and Unix mode
0600. The stable ASCII directory name separates users and profiles and supports
restart cleanup. Non-ASCII profiles use a private child of ProgramData or
/var/tmp, and a second one for their models. On Windows that one is held open in
the same way, so that it can't be replaced. On macOS and Linux an open folder can
still be moved. There, the sticky bit on /var/tmp keeps other accounts from doing
that. Legacy shared directories are not reused or recursively
removed because they can contain other users' files, with one exception: a
Whisper or text model that version 0.2.0 or earlier left in
`%ProgramData%\KnegisWhisper\cache\models` is used when the person installs that
model, and only after a private copy has the pinned size and SHA-256.
This protection does not retroactively remove recordings left there by older builds.

Every request declares a purpose; there is no unlabelled path. The webview has no HTTP capability
and no permission to reach arbitrary hosts. Startup requests have two exceptions: a summary
still queued when the app last closed, sent to the provider the person chose for summaries,
and the default-on, once-a-day automatic update check, due no earlier than 15 seconds after launch.
The summary worker claims queued jobs at startup and marks only in-flight jobs interrupted
(`summaries::start`, read from code under KNEG-343). The update check's switch is
"Check for updates automatically" on Settings > Diagnostics. There is no telemetry and no
hidden fallback: a provider failure fails the operation rather than quietly trying somewhere else.
See `NETWORK_BOUNDARY.md`.

**URL import is disabled.** It is the one place a user-typed URL would reach the network, and
the boundary this application can enforce stops at the URL as typed: `validate_import_url` checks
scheme, the vendor blocklist and a literal private-or-link-local host before anything is spawned,
but the fetch belongs to the `yt-dlp` sidecar — its own DNS resolution, its own redirects, and its
own extractor-generated requests, none of them observable here. DNS rebinding defeats an up-front
literal-host check by construction. Rather than ship an SSRF surface with a guard that cannot cover
it, `media_import_url` is unregistered as a command, `Notes > Upload` offers no URL field, and
`media:url-import` is `reachable: false`. Audio and video import, which take a local path and never
fetch anything, are unaffected — and that local path must be one a file dialog returned, which the
Webview section below describes. The full accounting, and what re-opening it requires, is in
`docs/NETWORK_BOUNDARY.md`'s "SSRF guards for URL import" section.

## Updates

The update check needs no key. `apps/desktop/src-tauri/src/updater.rs` sends an
unauthenticated request for this project's published releases, including prereleases.
"Check for updates" runs it manually. "Check for updates automatically" on
Settings > Diagnostics is on by default. A local due decision runs 15 seconds after
launch and hourly thereafter. It sends nothing until an automatic attempt is due
(at least 24 hours old, missing or in the future). The attempt time must be saved
before sending; a failed save sends nothing. See `docs/NETWORK_BOUNDARY.md`.

The check and the notice download and install nothing. Rust builds the release URL
from the repository field and tag, rather than trusting a URL from the response.
"Open release page" opens that URL in the default browser. A verified signature
is still required before any future code downloads or installs an update.
The app no longer reads `plugins.updater.pubkey`.

The bundler can produce signed update artifacts (`bundle.createUpdaterArtifacts`
in `apps/desktop/src-tauri/tauri.conf.json` is on), but release builds use
`tools/release/unsigned.json` to turn it off. No updater artifacts are produced.
This repository ships no keypair and generates none in its tooling or CI.
The following keypair procedure prepares for a future signed download. It is not
a precondition for the update check; a future download path must implement signature
verification and enable signed artifacts before using it:

1. From `apps/desktop`, run
   `npx tauri signer generate -w ~/.tauri/knegiswhisper.key` (any path
   outside this repository; `-p` sets a password instead of an interactive
   prompt). This writes a private key to that path and prints the matching
   public key to the terminal.
2. Paste the printed public key into `plugins.updater.pubkey` in
   `apps/desktop/src-tauri/tauri.conf.json` and commit that change. The
   public key is not a secret — it is what a client checks a downloaded
   update's signature against, the same role a TLS certificate's public half
   plays.
3. **Rebuild before testing a future signed download.** Tauri's
   `tauri::generate_context!()` embeds `tauri.conf.json` at compile time.
   A future verifier must read that embedded public key and verify the downloaded
   bytes. The current update check does not read it. An ordinary `cargo build`,
   `cargo run` or `npx tauri dev` rebuilds the context after a configuration edit;
   no `cargo clean` or special flag is needed.
4. Add the private key file's contents as the repository secret
   `TAURI_SIGNING_PRIVATE_KEY` (repository Settings > Secrets and variables >
   Actions). If step 1 set a password, also add
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. `.github/workflows/release.yml`
   reads both as environment variables on its `tauri build` step. The current
   unsigned override disables updater artifacts even if secrets are present.
   A future signed download needs a reviewed change to enable signed artifacts.
5. **The private key must never be committed, and must never be generated on
   a machine this project's CI or tooling controls.** It belongs nowhere in
   this repository, in `Cargo.lock`, or in any workflow file — only in the
   repository secret and, before that, on whatever machine ran step 1.

No updater signing is in place today. That does not block a notice linking to a
release page. The check needs a public repository, which this is
(checked 16 November 2026). Installed v0.1.1 still has the
old key gate and reports "Update checking is not securely configured". Its users
must download v0.2.0 by hand.

This feature does not depend on the `tauri-plugin-updater` crate. Every
request it makes stays behind `kw_network_policy::NetworkPolicy`, tagged
`RequestPurpose::OwnGithubReleasesUpdater` like every other network call in
this application, rather than through that plugin's own HTTP client — see
`crates/network-policy/src/lib.rs`'s module doc on why this crate stays the
only one that builds a `reqwest::Client`. The keypair procedure retains the
conventional public-key location for a future signed download.

Installing an update is not implemented. A check reports that a newer
release exists and where; nothing downloads or runs it without a further,
separate, explicit action, which is not part of this project today.

## Local API

Loopback only — never `0.0.0.0`, and not on the LAN by default. A 32-byte random bearer token
per start, compared with a constant-time comparison after a length check. Non-loopback peer
addresses are rejected even if the token matches. Request bodies are capped.

The version 2 discovery file carries the port, token and current desktop's public
TLS certificate. CLI and MCP check permissions on the open discovery file and
its containing directory, then verify the certificate before sending the bearer
or request body. Restarting the listener generates a new key and certificate. The
discovery file is deleted on shutdown. Its permissions differ
by platform, and this document used to claim `0600` everywhere, which was false. The mechanism is
`kw_security::file_acl`, shared with `kw_sidecar::pid`, and it is **applied and then read back** on
both platforms — some filesystems ignore mode bits, a DACL on a network redirector does not behave
like one in a home directory, and a token in a file whose sharing was never checked is the same
class of claim as a capture-exclusion flag reported `active` without asking the window.

- **Unix:** `0600` on the file, `0700` on the containing directory, both read back.
- **Windows:** an explicit DACL granting **the process's token user**, `NT AUTHORITY\SYSTEM` and
  `BUILTIN\Administrators`, and nobody else, applied with
  `PROTECTED_DACL_SECURITY_INFORMATION` so the profile directory's entries stop being inherited,
  and then read back entry by entry through `GetNamedSecurityInfoW`. The containing directory gets
  the same three, inheritable.

  **Not owner-only, on purpose.** An administrator can take ownership of any object and re-grant
  themselves anything, so a DACL that excludes them is theatre that breaks backup and repair
  tooling for nothing. What a confirmed Windows result claims is narrower and true: the
  *unexpected* trustees are gone and the inheritance that handed them down is off, both verified.
  The settings label says an administrator can still read the token, because they can.

  The grant is derived from `OpenProcessToken`/`TokenUser` rather than from the object's owner. On
  a machine whose policy makes `BUILTIN\Administrators` the owner of what an elevated process
  creates, an owner-derived DACL would omit the user and a later non-elevated run could not read
  its own file. Ownership is never taken and the SACL is never touched.

  **Measured on the machine that found the defect (2026-08-31).** Before, and unchanged across
  three measurements since 2026-08-26, `~/.knegiswhisper/local-api.json` inherited Modify for two
  trustees that were neither the user nor administrators — see
  [BENCH_CHECK.md](BENCH_CHECK.md) finding 2 for the `icacls` output. After a real
  `discovery::write` into a directory under `%USERPROFILE%`:

  ```
  C:\Users\AxelKarlsson\.knegiswhisper-acltest2
      AzureAD\AxelKarlsson:(OI)(CI)(F)
      NT AUTHORITY\SYSTEM:(OI)(CI)(F)
      BUILTIN\Administrators:(OI)(CI)(F)

  C:\Users\AxelKarlsson\.knegiswhisper-acltest2\local-api.json
      AzureAD\AxelKarlsson:(F)
      NT AUTHORITY\SYSTEM:(F)
      BUILTIN\Administrators:(F)
  ```

  Three trustees, no `(I)` on any of them, on both. The application can still read the file it
  wrote.

Two orderings in `discovery::write` are load-bearing. The **directory is restricted before the
temporary file is created**, so the temporary inherits a protected list and the token's bytes never
touch disk under the loose one; the empty temporary is then restricted in its own right before the
token is written into it, which closes the same window on Unix, where a `0700` directory does not
stop a `0644` file inside it. And the **read-back happens after the rename**, against the path the
caller is told about — verifying the temporary described a path that no longer existed by the time
the verdict was returned. Measured: a rename within one directory keeps the file object and its
whole security descriptor, `SE_DACL_PROTECTED` included.

The directory's verdict gates the file's (`file_acl::combine`). A perfectly restricted file inside
a directory another user may delete children of can be deleted and replaced, and a client then
reads an attacker's port and token — for this file, worse than being readable.

**The verdict is read when it is asked for, not remembered from the write.** `local_api_status`
and `cli_status` both call `discovery::inspect`, which re-reads the file's access list and the
directory's on every call — two `stat` calls on Unix, two `GetNamedSecurityInfoW` calls on Windows.
Something with write access to the parent that adds a trustee afterwards is reported the next time
a screen asks, rather than at the next launch (KNEG-110).

It **re-reads and never re-applies**, deliberately. Silently repairing an access list somebody
changed on purpose is its own kind of surprise, and a status screen has to be able to describe a
bad state without altering it. So the application will tell you the token file has been widened; it
will not quietly narrow it again.

**Corrected 2026-08-27:** this section used to go on to say that `Permissions::is_as_expected`
returned `true` for `InheritedFromProfile` and so `Integrations > Local API` showed no warning and
a sentence naming trustees nothing had read — true when written, and fixed by Task 14. That helper
has since been deleted outright; `DiscoveryPermissions::is_confirmed()` is the one decision both
the startup warning and both settings screens go through. It draws the line at **checked versus
unchecked**, not strict versus lax: the Windows state passes because the list was read back, and
`InheritedFromProfile` — now reachable only on a target that is neither Unix nor Windows — does not,
because nothing looked.

The MCP server talks to the desktop application through this authenticated local API. Stdio is its
only transport: there is no Streamable HTTP listener in `tools/knegiswhisper-mcp`, so the MCP
layer opens no port of its own. `notes_delete` moves a note to Trash, where the app can restore it,
and takes no confirmation. `transcriptions_delete` (a dictation and its transcript) and
`transcriptions_forget_audio` (its kept recording) delete permanently, so they refuse any call
without a literal `confirm: true` and declare `destructiveHint`. That makes the step explicit; it
is not authorisation, because an agent talked into deleting something can send the field too. An
MCP client should still be set to ask before running those two; the server cannot ask a person
itself. The CLI and the local API's `DELETE` routes take no such field.

## Webview

Strict CSP, no `unsafe-eval`. Capabilities are per-window and least-privilege: no shell, no
arbitrary filesystem access, no process spawning, no direct database or credential access, no
HTTP. Command payloads are typed and validated at the boundary; paths and URLs are validated
before use. The capability files themselves are enabled by name in `tauri.conf.json`'s
`security.capabilities`; a file that list does not name is parsed and ignored, which is what
KNEG-171 was, and `tools/capability-audit/scan.mjs` fails when the list and the directory disagree.

The application command dispatcher identifies callers by their native webview label.
The dashboard owns general commands. Each auxiliary window has an explicit list of commands
for its controls. The native speech pipeline sends private payloads directly to the webviews
that render them. An outstanding meeting offer also requires local confirmation before capture.

With a network-served development frontend, the desktop uses an isolated database and an
in-memory credential store. It creates a fresh temporary profile by default. An explicit
`KW_AUTOMATION_PROFILE` can reuse a development profile outside the ordinary data directory.
The Windows native visual-check launcher also isolates WebView2 browser data.
Release builds require bundled assets and a closed debugger before opening the ordinary profile.

The `recording` URI scheme serves the application-owned WAV attached to a note, addressed only by
note id. `recordings::serve` requires the dashboard webview and an active note. `recordings::resolve` accepts only a plain file
name and resolves it inside the app-owned recordings directory, so no path crosses the IPC boundary
in either direction. `recordings::response_for` answers byte-range requests for media seeking; the
handler refuses keys that are not plain file names, notes with no recording row, and every method
except `GET` and `HEAD`.

**`Notes > Upload`'s file pickers take a different shape from the rest, worth naming precisely
rather than folding into the paragraph above.** `pick_import_file` opens a real OS dialog and
returns the chosen path *to the renderer*, which holds it in React state and passes it as a plain
string to a separate command — `media_import_audio`, `media_import_video`, or `import_openwhispr` —
on a later click. **`commands::DialogGrants` records the exact string the picker returned and keeps
the chosen file open, and those three commands — the only three in the application that accept a path
at all — refuse anything that set does not hold.** A compromised renderer calling
`media_import_audio` directly with an arbitrary local path is refused before the file is opened,
which is what stops that file's contents from reaching a configured cloud transcription provider.

Transcript and summary exports get the destination from the native save dialog. The app
holds the selected parent directory and asks for native confirmation before replacing an
existing file. Publication checks the identity of the entry moved aside and requires an
empty destination name for the new file. If a concurrent writer claims the name during
replacement, its file stays in place and the error identifies the preserved previous file
inside the temporary `kw-export-…` directory. An interrupted replacement can also leave
the previous file there under the name `previous`.

On Windows, that directory and the exported file are limited to the current account, SYSTEM and
this computer's administrators, and the directory's access list is read back before anything is
written in it. In two kinds of places the application sets no limit, and an export gets the access
of the folder the person chose. A drive formatted as FAT32 or exFAT, as most USB sticks are, stores
no access lists. On a network share another computer keeps the list. If it doesn't know this
account, the list can shut the person out, and the application can't tell beforehand. So no share
gets one, not even a share inside a company domain, which could keep it. The other protections are
the same. The chosen folder is held open, so that it can't be replaced, and so are the folders above
it. One of those that the person may not open is left out, unless it is seen to be a link, which is
refused. An export can then still end up elsewhere in two cases. Some Samba servers let another
computer rename a folder that was left out. And a link inside such a folder can't be seen, so
whoever made it can point it elsewhere. `notes export --output` follows the same rule.

After authorization, ffmpeg reads a private copy made from the retained handle. For a SQLite
selection, a source read transaction holds the snapshot while the application copies the
main file and its WAL prefix into private staging. It checks file identity and contents
before opening that copy. This preserves committed WAL rows from an open source. On startup
the profile lock holder removes private database snapshots left by an interrupted import.

Four properties of that set, each a deliberate choice. Unknown strings are refused by exact
in-memory lookup before any canonicalization or metadata access, including remote filesystem
access. Known strings are opened again and must still lead to the file that was chosen.
Non-UTF-8 picker names are refused before returning a lossy string. And a grant lasts as long as the
screen can use the pick. It ends when the import has succeeded, when another file is chosen in its
place, when the page closes, or when the window closes while nothing is being imported. It has to
end, because the file is held open: until then its drive can't be ejected, and a deleted file keeps
its space. A failed import keeps the grant, because the screen offers the same file for another try.
No time limit ends it, because the review step can legitimately sit open across a sidecar install of
tens of megabytes. At most one recording and one database are held, so a renderer calling the picker
in a loop cannot grow the set.

**What is asserted and what is not.** Tests in `apps/desktop/src-tauri/src/media/tests.rs` and
`apps/desktop/src-tauri/src/commands/import_dialog.rs` cover the refusal, the retry, when a grant
ends, and an ungranted credential-file path. One of them calls all three import commands through a
mock window and checks that each refuses a path nobody chose. The same call in the running
application hasn't been tried. It is item 1 under `docs/BENCH_CHECK.md`'s Task 12 heading.

## Sidecars and downloaded models

Explicitly allowlisted; the frontend cannot spawn a process. Sidecar downloads are pinned by
version and verified by digest — `kw_sidecar::manifest::Asset` cannot represent an executable
without one, so an unpinned binary does not deserialize rather than skipping verification.
Temporary files are created with restrictive permissions. "Data on this computer" says when
temporary audio is removed.

**The digest that was checked is now written down** (2026-09-01, KNEG-113). Until then it was
verified against the download and then forgotten, so an installed sidecar could be proved to exist
and never to be the one this build pins — the machine this was written on ran a `whisper` sidecar
a week behind its own manifest and nothing would ever have said so. `install` writes a
`.kw-install.json` into the directory it promotes, and `kw_sidecar::record::freshness` compares it
against the pinned digest.

**Read it as a staleness check and not as a tamper check.** It proves the directory was produced by
extracting the archive with that digest. Nothing re-hashes an installed executable, and the record
is an ordinary file that anything able to write to the directory could rewrite — so it detects a
sidecar left behind by an older release, not one substituted by an attacker who already has write
access there. An install made before the record existed reports `Unknown`, which is neither
`Current` nor `Stale`, for the same reason `VerifiedBy::StatedDigest` is not `Digest`.

### What is bounded, and what is ceilinged

A **bound** caps the download before the bytes reach disk. A **ceiling** caps what an archive may
write when it is unpacked. They answer different exposures, and neither is the digest.

The digest is the strongest check and it is also the *last* one: `kw_sidecar::integrity::verify`
cannot run until the file is on disk. So a hostile or broken mirror gets one window in which to
fill the disk with something that will be rejected afterwards, and the download bound is what
closes that window. The extraction ceiling then sits behind a digest that has already matched,
because a pinned archive can still be a decompression bomb if whoever pinned it was wrong.

| asset class | download bound | extraction ceiling |
| --- | --- | --- |
| Sidecar binaries (whisper, llama, ffmpeg, yt-dlp, sherpa) | `sizeBytes`, exact | `maxExtractedSizeBytes` |
| Parakeet/sherpa ASR models | `expectedSizeBytes`, exact | `maxExtractedSizeBytes` |
| Whisper `.bin` models | `expectedSizeBytes`, exact | none — not an archive |
| Local text-generation GGUFs | `sizeBytes` where measured; none where declared | none — not an archive |

**Every downloadable asset above is digest-checked as of 2026-08-31, but not all to the same
standard, and the difference is reported rather than averaged.** Sidecar binaries, whisper models
and Parakeet archives are pinned to bytes this project downloaded and hashed. Thirty-two of the
thirty-nine local-LLM GGUF objects are pinned to Hugging Face's stated `lfs.oid` instead: a real
SHA-256 of the object — git-lfs is content-addressed on it — delivered over the same channel as the
bytes. That catches a corrupted transfer, a truncation the length survived, and an accidental
re-upload; it does not catch a compromised huggingface.co, because one host would serve both halves
of the comparison. The remaining seven were downloaded and hashed here, one per publishing
organisation, which is how the stated metadata was tested: thirteen objects across eight
organisations, 30.08 GiB, no disagreement. `local_model::VerifiedBy` carries `StatedDigest` as a
state of its own and the screen prints a different sentence for it, so the weaker pin is never
displayed as the stronger one. Measuring all thirty-nine is 202 GB of downloading, which is the
cost decision this trade is made against (KNEG-45).

**A digest only bounds a transfer if it and the URL describe the same object.** Until 2026-08-31
every model URL ended `resolve/main`, a branch pointer: the bytes behind it changed whenever the
publisher pushed, so a digest measured on Monday would refuse Tuesday's install — the correct
refusal, for a reason that had nothing to do with the user or the download. All 45 Hugging Face
URLs now name a commit, measured into `HF_REVISIONS` by `node tools/model-pin/pin.mjs --revisions`
and held by four generator guards. This is **not** a stronger integrity claim; the digest is still
what proves the bytes. It removes a class of spurious failure and makes the URL and the digest
describe the same objects by construction.

**Sherpa and diarization downloads now name fixed Hugging Face commits.** The four
ASR models and pyannote segmentation use per-file manifests. The English WeSpeaker ResNet34 LM embedding uses
`csukuangfj/speaker-embedding-models` at revision
`7829dca2f727a909e19d85983779c16db91a8f98` (KNEG-319).
The 2026-12-21 download matched the benchmark file at 26,530,589 bytes
with SHA-256 `ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b`.
The Rust installer verified the file in a temporary directory. Existing
CAM++ installations still work for anonymous speaker labels until the
user installs the new model.

`--verify-stated` reads the tree at the pinned commit, including ResNet34 LM's LFS
metadata. No model GitHub release targets remain, so it makes no requests to
`api.github.com`; this also removes the unauthenticated rate-limit failure from
the scheduled workflow's third step on 2026-11-23. `--verify` still downloads and
hashes bytes. Read from the code: the single-file installer uses the same
`UserTriggeredModelDownload` purpose and bounded network-policy method as the
per-file installer; public HTTPS and validated redirects permit Hugging Face.
The install-time size/digest checks still guard publication of the final file.

To repeat the ResNet34 LM check, run `node tools/model-pin/pin.mjs --verify --only wespeaker-resnet34-lm-en`.
Measured 2026-11-24: `node tools/model-pin/pin.mjs --verify-stated` passed over
57 objects in 42 tree requests and made no request to `api.github.com`.

A publisher can still delete or rewrite a repository's history. In that case the
download fails its check and installs nothing; different weights cannot be installed.
A fixed commit does not guarantee permanent hosting or establish model quality.

**"Within a week" assumes the weekly job reaches every target, and on 2026-10-05 it did not.** One
connection GitHub closed ended `sidecar-pin --verify` at its 19th of 21 targets, and the two steps
after it, `--verify` for the models and `--verify-stated`, were skipped (run 37301488812). Since
KNEG-413 both tools retry a dropped connection twice, from byte 0, and only the transport: a
download that arrives whole and disagrees with its pin is a disagreement, never retried into
agreement. A target that still cannot be reached is reported and the run continues, and each step
of `.github/workflows/pin-verify.yml` runs whether or not the one before it passed. A red run can
therefore mean "unreachable" rather than "swapped"; the log says which.

**A bound is only ever an exact figure.** Every bound above comes from a measurement:
`tools/sidecar-pin/pin.mjs` and `tools/model-pin/pin.mjs` take the length from `stat` after a full
download, never from `content-length`, because a truncated body agrees with its own header. A
*declared* length cannot bound a transfer — the true length may be on either side of it, so a
bound built from one refuses legitimate installs. That is not hypothetical: eighteen of
thirty-five local GGUFs were declared 6.7–7.9% larger than the file Hugging Face serves
(KNEG-101), and a bound on those figures would have refused all eighteen mid-transfer. The
eighteen are measured now; a model added to the registry before anybody measures it is downloaded
unbounded and checked against its declared size afterwards, which is degraded rather than broken.

**A ceiling is a judgement, and says so where it is written.** `maxExtractedSizeBytes` is the
measured extracted total plus headroom, not a measurement — `withHeadroom` in
`tools/sidecar-pin/pin.mjs` states the rule and `SHERPA_PINS` in
`tools/integration-audit/generate-provider-registry.mjs` records the reasoning for its two
hand-chosen figures. Headroom errs high on purpose: being wrong high costs protection, being wrong
low refuses a legitimate install.

One gap is recorded rather than implied. Neither a whisper `.bin` nor a GGUF has a
`maxExtractedSizeBytes`, because neither is an archive: both are downloaded and never unpacked, so
the only thing an unverified one can produce is bad output.

`extract_tar_xz` used to hold the whole decompressed tar in memory before reading an entry, which
made a `.tar.xz` a memory bomb independent of any output ceiling. **Closed on 2026-08-31
(KNEG-106):** the decompressor runs on its own thread writing into a bounded channel, so the bytes
in flight are capped at one megabyte however large the archive decompresses to. What that does
*not* cover is `lzma-rs`'s own LZMA2 dictionary, whose size the xz header declares and which is
allocated inside the decompressor — a few megabytes for any real archive, and not attacker-chosen
here, because extraction only runs after a mandatory SHA-256 matched.

## Logging

Never logged: API keys, OAuth tokens, local API bearer tokens, raw clipboard contents, raw audio,
credential file contents, or full transcripts by default. Secrets are redacted at the logging
boundary rather than at each call site, so a new call site cannot forget.

The log is also written to one file on this computer, `logs\knegiswhisper.log` in the
application's data directory, because a release build has no console: without the file, an
application that closed left nothing to read. A panic is appended to it, with its location and a
backtrace. A panic on the main thread ends the process; in a task or another thread it ends that
work only. The file is started again past 5 MB, at
launch and while the application runs, with the previous one kept beside it. Nothing sends it anywhere; Settings > Diagnostics shows where it
is, for a person to attach to a report. The rule above is what keeps it safe to attach, and the
file makes that rule matter more than it did when the log reached only a developer's terminal.

## Recording indication

When recording is active the user gets a visible indicator. The application does not record
silently, and it will not conceal recording from the person using it — a design constraint, not a
setting.

## Observing other applications

On Windows the application enumerates **which processes currently hold an audio capture session**,
through `IAudioSessionManager2`, once per detection poll. It exists for one reason: new Microsoft
Teams runs a call inside `ms-teams.exe` and spawns no child process, so the process table cannot
tell a call from an open client and the microphone can.

What that reads, exactly, and what it does not:

- **Read:** a process id and image name per active capture session, on every active capture
  endpoint. Nothing else about those processes.
- **Not read:** no other application's audio. Enumerating sessions asks Windows for a state it
  already publishes to any process on the desktop; it does not attach to a stream, open a device,
  or observe a sample. Nothing here can hear another application.
- **Not stored and not logged.** The list is held in memory for the life of one poll and reaches
  only the meeting screen. It is not written to the database and no log line contains it.
- **Windows only.** Linux and macOS read nothing, and `Settings > Meetings` reports which of those
  this machine is — because "Teams is open and not in a call" and "Teams is open and nobody
  looked" are the same sentence with opposite meanings.

**It suggests; it never records.** A detection can only put an offer on screen. Nothing in this
path can start a recording, which is the same rule the process-based detectors already follow.

## What we deliberately do not do

No process hiding, no anti-forensics, no security-software evasion, no attempt to bypass
administrator controls, and no attempt to hide recording from the local user.

The privacy overlay is excluded from screen capture on a best-effort basis where the OS supports
it, and `PLATFORM_SUPPORT.md` reports honestly where it does not. We do not describe the
application as undetectable.
