# Database upgrade coverage

The supported starting points are a clean profile and each numbered,
successfully applied prefix of the SQLx migration ledger in
`crates/storage/migrations`. The current matrix starts with 0001 and runs
through the latest migration, including reopening the current schema.
The separate user-selected import of older products has its own format.

Run `cargo test --locked --profile ci -p kw-notes-core --test upgrades -- --nocapture`
to see each starting version. The Rust CI job runs this integration test in
the workspace suite and publishes the version table in the job summary.
To retain the table locally, set `KW_UPGRADE_REPORT` to an absolute path
for a new Markdown report in a writable directory.

## Fixtures

`crates/notes-core/tests/upgrades.rs` builds an isolated file for each prefix
with the actual migration bytes, checksums and ledger. All examples are
synthetic. Features appear at their real schema boundary.

| First version | Contents exercised |
| --- | --- |
| 0001 | Saved settings, Unicode notes, folders, text, summary, transcript and dictation history |
| 0002 | Attached, generated PCM WAV and its full sample sequence |
| 0003 | A stalled import |
| 0005 | Edited summary revision, source and in-flight job |
| 0011 | A trashed note that must stay out of search |
| 0015 | Interrupted speaker processing |
| 0020 | A distinct provisional note and its unclaimed audio |
| 0027 | A speech model installation interrupted before completion |
| 0028 | Interrupted re-transcription with the original note and recording preserved |

Each database is opened twice through `kw_storage::Db::open`. Both passes
check the migration ledger, integrity, foreign keys, data, search hits and
transcript row links. Production recovery functions run after the first
migration and again after reopening. An in-flight job must survive migration
and be marked interrupted exactly once without running a provider.

## Automatic backups

Before a pending schema upgrade, the app writes a SQLite snapshot beside
the existing database. A new database and a database already on the current
schema need no backup. Before SQLite writes any pages the app restricts and
checks access to the snapshot. Windows permits the current account, SYSTEM
and local administrators. Unix permits only the owner. SQLite's VACUUM INTO
includes committed changes in the write-ahead log. The app checks the
snapshot's schema version and integrity, syncs it to disk, then publishes it
without replacing an existing file. If this fails, migrations do not start.
A search index that does not match its rows is no failure, because it can be
made again from them.

On Windows the desktop keeps the profile directory open while it uses
temporary audio files. The directory handle permits renaming the verified
backup inside the profile while preventing replacement of the directory itself.

For the standard profile, the file is named
`knegiswhisper.db.pre-upgrade-v<old-version>-<sha256>.sqlite`.
An identical retry reuses the verified contents. Changed data gets its own
copy. Leave space for a full snapshot on every attempt. They contain private
notes, settings, transcripts and history, so they don't stay (KNEG-711):

- The app removes a copy 14 days after the last upgrade attempt that used it,
  at a start with no upgrade pending.
- Deleting something for good removes all of them at once: clearing dictation
  history, deleting a dictation, Delete forever and Forget voice. What was
  deleted would otherwise still be in the copy.

To keep a copy longer, move it out of the profile first. A database snapshot
excludes audio files, sidecars and OS credentials.

To test a rollback, quit all copies of the app and preserve the entire current
profile. In a separate, empty profile, copy the matching backup under the
original database name, normally `knegiswhisper.db`. Retain the backup itself.
Never combine this copy with another database's WAL or SHM files. Restore
matching recordings and other profile files from a full backup if needed.
Open the copy with the build for that schema and check notes, settings,
search and recording links before using it. Edits made after the snapshot
will be absent. A file ending in `.partial` is incomplete.

## One rewrite after 0030

Migrations 0030 and 0031 make the search indexes again, without text that was
deleted earlier. The first start after 0030 also rewrites the whole file once,
because that text is still in unused parts of it. The rewrite needs free space
for a second copy. `PRAGMA user_version` is 1 when it is done. If it fails, the
database is unchanged and the next start tries again.

The upgrade and the rewrite use a single connection, and the application's
other connections are opened after it closes. With others open, one of them
answered its next statement with "no such table" in 48 of 500 tries.

## A speech service stored by 0032

Speech no longer goes to OpenAI when no service is chosen. Migration 0032 stores
OpenAI as the choice for a profile that has dictated or imported a file through
it and whose setting names no service. History that came from OpenWhispr doesn't
count. `crates/storage/tests/speech_choice_upgrade.rs`
covers which profiles that is.

## Interruption and recovery

The test copies a closed synthetic database and injects a failing SQLite
trigger on the SQLx ledger insert during upgrades 0005 → 0006, 0010 → 0011
and 0022 → 0023. These exercise a search rebuild, Trash, and a multi-table
upgrade. The failed version's new column and ledger entry must both be
absent after reopening the copy. Removing the test fault allows normal
startup to retry the whole version. This is a deterministic write fault.
It does not reproduce physical power loss.

For an actual failed upgrade, close the application, preserve a complete copy
of the profile including the SQLite database, WAL, SHM and recordings, then
resolve the storage error before reopening the same build. Keep the original
copy untouched if startup still fails. Never edit migration checksums, discard
a WAL, or point an older build at an upgraded database. Use the complete
pre-upgrade backup if a prior build is required.
