//! Issue and verify file picker grants before opening a selected import.

use super::*;

/// What an import command says when it was handed a path no dialog produced.
///
/// Unknown paths and changed selections get the same refusal.
const UNGRANTED_PATH: &str = "this file was not chosen through the import dialog, or is no \
                              longer where it was. Choose it again.";

/// The paths a real OS file dialog has returned, for as long as the screen can
/// import them.
///
/// **An import command reads a path only if this set holds it.** The renderer
/// has no independent way to *obtain* a path — `capabilities/default.json`
/// grants exactly `["core:default"]`, so there is no filesystem, dialog, shell
/// or HTTP capability to get one from — but nothing used to *check* that, and
/// a compromised renderer (which `docs/SECURITY.md`'s threat model includes)
/// could call `media_import_audio` with any local path at all. With a cloud
/// transcription provider configured, that file's contents then left the
/// machine. This set is what closes that: [`pick_import_file`] is the only
/// thing that puts a path in it, and [`media::media_import_audio`],
/// [`media::media_import_video`] and [`import_openwhispr`] are the only three
/// commands that take a path, so the surface is closed.
///
/// [`media::media_import_audio`]: crate::media::media_import_audio
/// [`media::media_import_video`]: crate::media::media_import_video
///
/// **A grant lasts as long as the screen can use the pick.** It ends when the
/// import has succeeded, when another file is picked in its place, or when the
/// page or the window closes ([`release_import_files`]). It has to end, because
/// it holds the file open: until then the drive cannot be ejected, and a
/// deleted file keeps its space. Single-use would break retry-after-failure,
/// which exists today — `NotesUpload.tsx`'s `catch` leaves the picked path in
/// state, so the same file can be tried again after a failed conversion. A time
/// bound would refuse a file the user really did pick if they left the review
/// step open, and they realistically will: that screen can sit on a picked path
/// across an ffmpeg install of tens of megabytes. This is the same argument
/// `meeting::Watcher::offered` makes for keying on the provider rather than on
/// a timestamp — read that field's doc comment; a time-tuned rule gets one of
/// its two cases wrong whichever way it is set, and identity gets both right.
///
/// **An exact picker string is checked before any filesystem access.** Each
/// selection also holds its opened file. Only a known string may be
/// resolved again, and it must still name the same object. This prevents an
/// ungranted UNC path from causing network access during canonicalization.
/// Non-UTF-8 selections are refused rather than returning a lossy alias.
#[derive(Debug, Default)]
pub struct DialogGrants(std::sync::Mutex<VecDeque<DialogGrant>>);

#[derive(Debug)]
struct DialogGrant {
    selection: ImportSelection,
    input: std::sync::Arc<crate::picked_input::PickedInput>,
}

impl DialogGrants {
    /// Remember `path` as dialog-returned, and answer with its canonical form.
    #[cfg(test)]
    pub(crate) fn grant(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.grant_selection(path, false).map(|(key, _)| key)
    }

    pub(super) fn grant_selection(
        &self,
        path: &Path,
        database: bool,
    ) -> std::io::Result<(PathBuf, ImportSelection)> {
        let selected = path
            .to_str()
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the selected path is not valid UTF-8",
                )
            })?
            .to_owned();
        let input = std::sync::Arc::new(crate::picked_input::PickedInput::new(path, database)?);
        let key = input.path.clone();
        let selection = ImportSelection {
            id: uuid::Uuid::new_v4().to_string(),
            path: selected,
        };

        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // The screen holds one recording and one database at a time, so a new
        // pick ends the one before it. A path is found by its string, so the
        // same string is never held twice either.
        held.retain(|existing| existing.input.database != database);
        held.retain(|existing| existing.selection.path != selection.path);
        held.push_back(DialogGrant {
            selection: selection.clone(),
            input,
        });

        Ok((key, selection))
    }

    /// The chosen file to import, or a refusal.
    ///
    /// Unknown strings are refused in memory, without filesystem resolution.
    /// A selected path that disappeared or now resolves elsewhere gets the same
    /// refusal. Repeat imports remain authorized for the lifetime of the grant.
    pub(crate) fn authorise(
        &self,
        path: &str,
    ) -> CmdResult<std::sync::Arc<crate::picked_input::PickedInput>> {
        self.resolve_source(path, |input, path| input.matches(path))
    }

    /// Let go of a pick whose import has succeeded, and so of its file.
    ///
    /// By the pick itself and not by its path: the same file may have been
    /// picked again while the import ran, and that one is still to come. A
    /// `Weak`, so that waiting for the import does not hold the file open.
    pub(crate) fn release(&self, picked: &std::sync::Weak<crate::picked_input::PickedInput>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|grant| !std::sync::Arc::downgrade(&grant.input).ptr_eq(picked));
    }

    /// Closing to the tray releases individual unused picks. A late close
    /// must never end a new selection, even of the same path. A page teardown
    /// releases all picks. An active import owns its input until it is copied.
    fn release_selection(&self, id: Option<&str>) {
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match id {
            Some(id) => held.retain(|grant| grant.selection.id != id),
            None => held.clear(),
        }
    }

    #[cfg(test)]
    pub fn authorised_path(&self, path: &str) -> CmdResult<PathBuf> {
        self.authorise(path).map(|input| input.path.clone())
    }

    #[cfg(test)]
    pub(super) fn authorise_with(
        &self,
        path: &str,
        resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
    ) -> CmdResult<PathBuf> {
        self.resolve_source(path, |input, path| {
            resolve(path).is_ok_and(|resolved| input.matches(&resolved))
        })
        .map(|input| input.path.clone())
    }

    pub(super) fn resolve_source(
        &self,
        path: &str,
        verify: impl FnOnce(&crate::picked_input::PickedInput, &Path) -> bool,
    ) -> CmdResult<std::sync::Arc<crate::picked_input::PickedInput>> {
        let expected = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|grant| grant.selection.path == path)
            .map(|grant| std::sync::Arc::clone(&grant.input))
            .ok_or_else(|| UNGRANTED_PATH.to_owned())?;
        if verify(&expected, Path::new(path)) {
            Ok(expected)
        } else {
            Err(UNGRANTED_PATH.to_owned())
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod dialog_grant_tests {
    use super::*;
    use crate::picked_input::PickedInput;
    use std::sync::{Arc, Weak};

    /// Pick `path`. The answer tells whether anything still holds its file.
    fn pick(grants: &DialogGrants, path: &Path, database: bool) -> Weak<PickedInput> {
        std::fs::write(path, b"fixture").unwrap();
        grants.grant_selection(path, database).unwrap();
        Arc::downgrade(&grants.authorise(path.to_str().unwrap()).unwrap())
    }

    #[test]
    fn selected_paths_are_rechecked_under_the_exact_name_that_was_picked() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("picked.wav");
        std::fs::write(&selected, b"synthetic audio").unwrap();
        let alias = dir.path().join(".").join("picked.wav");
        let canonical = selected.canonicalize().unwrap();
        let grants = DialogGrants::default();
        for path in [&alias, &selected] {
            assert_eq!(grants.grant(path).unwrap(), canonical);
            assert_eq!(
                grants.authorised_path(path.to_str().unwrap()).unwrap(),
                canonical
            );
        }
        assert!(grants.authorised_path(alias.to_str().unwrap()).is_err());
        let mut calls = 0;
        let changed = grants.authorise_with(selected.to_str().unwrap(), |_| {
            calls += 1;
            Ok(dir.path().join("different-target.wav"))
        });
        assert_eq!(calls, 1);
        assert_eq!(changed.unwrap_err(), UNGRANTED_PATH);
        std::fs::remove_file(&selected).unwrap();
        assert_eq!(
            grants
                .authorised_path(selected.to_str().unwrap())
                .unwrap_err(),
            UNGRANTED_PATH
        );
    }

    #[test]
    fn a_new_pick_ends_the_one_before_it_in_the_same_form() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.wav");
        let grants = DialogGrants::default();
        let database = pick(&grants, &dir.path().join("old.db"), true);
        let replaced = pick(&grants, &first, false);
        let chosen = pick(&grants, &dir.path().join("second.wav"), false);

        assert!(replaced.upgrade().is_none(), "the first file is open");
        assert!(grants.authorised_path(first.to_str().unwrap()).is_err());
        assert!(chosen.upgrade().is_some());
        assert!(database.upgrade().is_some());

        // The page closes with both still chosen.
        grants.release_selection(None);
        assert!(chosen.upgrade().is_none());
        assert!(database.upgrade().is_none());
    }

    #[test]
    fn a_finished_import_lets_go_of_its_own_pick_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picked.wav");
        let grants = DialogGrants::default();
        let imported = pick(&grants, &path, false);
        // The same file, picked again while the first import of it still ran.
        let next = pick(&grants, &path, false);
        grants.release(&imported);
        assert!(next.upgrade().is_some());

        grants.release(&next);
        assert!(next.upgrade().is_none(), "the file is still open");
        assert_eq!(
            grants.authorised_path(path.to_str().unwrap()).unwrap_err(),
            UNGRANTED_PATH
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_lossy_picker_name_is_not_granted() {
        use std::os::unix::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
        assert!(DialogGrants::default().grant(&path).is_err());
    }

    #[test]
    fn ungranted_paths_never_reach_the_filesystem() {
        let grants = DialogGrants::default();
        for path in [
            r"\\attacker.invalid\share\audio.wav",
            "//attacker.invalid/share/audio.wav",
            r"\\?\UNC\attacker.invalid\share\audio.wav",
            r"\\.\pipe\untrusted",
            r"C:\unselected\file.wav",
            "/unselected/file.wav",
        ] {
            let err = grants
                .authorise_with(path, |_| {
                    panic!("ungranted input reached filesystem resolution");
                })
                .unwrap_err();
            assert_eq!(err, UNGRANTED_PATH);
        }
    }
}

/// Import an existing OpenWhispr database.
#[derive(Debug, Clone, Deserialize, ts_rs::TS)]
pub struct ImportRequest {
    /// Absolute path to the source `transcriptions.db`, as
    /// [`pick_import_file`] returned it.
    pub path: String,
}

/// Import through a read-only source connection into this database.
/// SQLite may update the transient `-shm` index beside a WAL source.
///
/// **The path must be one a real dialog returned** — see [`DialogGrants`].
/// `kw_storage::import::from_openwhispr` checks `exists()` rather than
/// `is_file()`, so the grant is the only thing standing between this command
/// and any readable path the caller names.
#[tauri::command]
pub async fn import_openwhispr(
    state: State<'_, AppState>,
    grants: State<'_, DialogGrants>,
    request: ImportRequest,
) -> CmdResult<kw_storage::import::ImportReport> {
    let input = grants.authorise(&request.path)?;
    let picked = std::sync::Arc::downgrade(&input);
    kw_storage::import::ensure_target_is_empty(state.db().pool())
        .await
        .map_err(|e| fail("import", e))?;
    let original = input.path.clone();
    let scratch = state
        .import_scratch_directory()
        .map_err(|e| fail("could not open the import scratch directory", e))?;
    let snapshot = input
        .stage_database(scratch)
        .await
        .map_err(|e| fail("could not snapshot the selected database", e))?;
    let mut report = kw_storage::import::from_openwhispr(
        state.db(),
        &snapshot.path().join("source.sqlite"),
        state.credentials(),
    )
    .await
    .map_err(|e| fail("import", e))?;
    report.source = original;
    grants.release(&picked);
    Ok(report)
}

/// Only the exact picker path authorises an import. The ID is for release only.
#[derive(Debug, Clone, Serialize, TS)]
pub struct ImportSelection {
    pub id: String,
    pub path: String,
}

/// Which file `pick_import_file` is being asked to find.
///
/// A closed enum rather than a filter typed by the frontend, the same
/// reasoning as `media::MediaSidecar`: the title and extension list are fixed
/// by this command, not invented by whoever calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPickKind {
    Audio,
    Video,
    OpenWhisprDatabase,
}

/// The dialog title, filter name and extensions for one [`ImportPickKind`].
///
/// Pure, so it is unit-testable without an `AppHandle` — see the module doc's
/// note on why a Tauri-dependent function cannot be named as a value in a
/// test.
pub(super) fn import_pick_dialog(
    kind: ImportPickKind,
) -> (&'static str, &'static str, &'static [&'static str]) {
    match kind {
        ImportPickKind::Audio => (
            "Choose an audio file",
            "Audio",
            &[
                "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "aiff",
            ],
        ),
        ImportPickKind::Video => (
            "Choose a video file",
            "Video",
            &["mp4", "mov", "mkv", "avi", "webm", "m4v"],
        ),
        ImportPickKind::OpenWhisprDatabase => (
            "Choose transcriptions.db",
            "SQLite database",
            &["db", "sqlite", "sqlite3"],
        ),
    }
}

/// Open a native "choose a file" dialog and return the path picked, or `None`
/// if the user cancelled.
///
/// **What this guarantees, and what it does not.** The renderer has no
/// independent way to *obtain* a path: there is no filesystem or dialog
/// capability in `capabilities/default.json`, so the only path a caller can
/// ever have seen is one a real OS dialog produced through this command.
///
/// **It is not the shape `note_export_to_file` uses, and it is confirmed
/// rather than assumed.** That command fuses picking and writing into one
/// atomic call, so the frontend never sees or supplies a path at all. Fusing
/// pick and import the same way would fight `Notes > Upload`'s
/// pick-then-review-then-confirm flow, which a single-click save does not
/// need, so this command still hands the chosen path *back* to the renderer,
/// which holds it in state and passes it as a plain string to a separate
/// command (`media_import_audio`, `media_import_video`, `import_openwhispr`)
/// on a later click. What makes that safe is [`DialogGrants`]: the exact
/// returned string and its opened object are recorded, and those three
/// commands authorise against that set before reading anything. A path no
/// dialog produced is refused.
///
/// The pure policy tests are backed by a mock-webview IPC test which invokes
/// all three import commands by their exported names. A real picker check still
/// belongs in the bench sequence because only the OS dialog can prove the
/// person-facing flow; see `docs/BENCH_CHECK.md`'s Task 12 entry.
#[tauri::command]
pub async fn pick_import_file(
    window: tauri::WebviewWindow,
    grants: State<'_, DialogGrants>,
    kind: ImportPickKind,
) -> CmdResult<Option<ImportSelection>> {
    use tauri_plugin_dialog::DialogExt as _;

    let (title, filter_name, extensions) = import_pick_dialog(kind);

    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .add_filter(filter_name, extensions)
        .pick_file(move |chosen| {
            // The receiver is dropped only if this command was cancelled, in
            // which case there is nobody left to tell.
            let _ = tx.send(chosen);
        });

    let Some(chosen) = rx
        .await
        .map_err(|e| fail("the open dialog closed unexpectedly", e))?
    else {
        return Ok(None);
    };

    let path = chosen
        .into_path()
        .map_err(|e| fail("could not resolve the chosen path", e))?;

    // On Linux the dialog doesn't keep its window from being closed. Nobody
    // would see the choice then, and the file would stay open behind it.
    if !window.is_visible().unwrap_or(true) {
        return Ok(None);
    }

    // Granted before the path is handed over, so the renderer never holds a
    // string no import command will accept.
    let (_, selection) = grants
        .grant_selection(&path, matches!(kind, ImportPickKind::OpenWhisprDatabase))
        .map_err(|e| fail("could not resolve the chosen path", e))?;

    // The display string is recorded alongside the resolved path: the
    // screen shows this path to the person who picked it and derives the note
    // title from its file name, and Windows' verbatim `\\?\C:\...` form is not
    // something to put in front of anyone. `grant` already refused lossy names.
    Ok(Some(selection))
}

/// Release one unused selection on window close, or all on page teardown.
///
/// Async, so that closing a file on a slow drive never holds up the window.
#[tauri::command]
pub async fn release_import_files(
    grants: State<'_, DialogGrants>,
    selection_id: Option<String>,
) -> CmdResult<()> {
    grants.release_selection(selection_id.as_deref());
    Ok(())
}
