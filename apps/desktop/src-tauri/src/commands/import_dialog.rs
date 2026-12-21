//! Issue and verify file picker grants before opening a selected import.

use super::*;

/// What an import command says when it was handed a path no dialog produced.
///
/// Unknown paths and changed selections get the same refusal.
const UNGRANTED_PATH: &str = "this file was not chosen through the import dialog, or is no \
                              longer where it was. Choose it again.";

/// The paths a real OS file dialog has returned this session.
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
/// **Session-lifetime, and bounded by count rather than by time.** A grant
/// lasts until the application exits. Single-use would break
/// retry-after-failure, which exists today — `NotesUpload.tsx`'s `catch`
/// leaves the picked path in state, so the same file can be tried again after
/// a failed conversion. A time bound would refuse a file the user really did
/// pick if they left the review step open, and they realistically will: that
/// screen can sit on a picked path across an ffmpeg install of tens of
/// megabytes. This is the same argument `meeting::Watcher::offered` makes for
/// keying on the provider rather than on a timestamp — read that field's doc
/// comment; a time-tuned rule gets one of its two cases wrong whichever way it
/// is set, and identity gets both right.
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
    selected: String,
    input: std::sync::Arc<crate::picked_input::PickedInput>,
}

impl DialogGrants {
    /// Remember `path` as dialog-returned, and answer with its canonical form.
    #[cfg(test)]
    pub(crate) fn grant(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.grant_selection(path, false)
    }

    pub(super) fn grant_selection(&self, path: &Path, database: bool) -> std::io::Result<PathBuf> {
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

        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Re-picking a path moves it to the newest end rather than leaving it
        // where it was. The file just chosen is the one about to be imported,
        // so it must not be the one the bound evicts.
        held.retain(|existing| existing.selected != selected);
        held.push_back(DialogGrant { selected, input });
        while held.len() > MAX_DIALOG_GRANTS {
            held.pop_front();
        }

        Ok(key)
    }

    /// The canonical path to import, or a refusal.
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
            .find(|grant| grant.selected == path)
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

    #[test]
    fn selected_paths_are_rechecked_and_keep_each_explicitly_picked_alias() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("picked.wav");
        std::fs::write(&selected, b"synthetic audio").unwrap();
        let alias = dir.path().join(".").join("picked.wav");
        let grants = DialogGrants::default();
        let canonical = grants.grant(&selected).unwrap();
        grants.grant(&alias).unwrap();
        for path in [&selected, &alias] {
            assert_eq!(
                grants.authorised_path(path.to_str().unwrap()).unwrap(),
                canonical
            );
        }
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
    fn repicking_refreshes_the_grant_without_consuming_it() {
        let dir = tempfile::tempdir().unwrap();
        let grants = DialogGrants::default();
        let first = dir.path().join("0");
        for n in 0..MAX_DIALOG_GRANTS {
            let path = dir.path().join(n.to_string());
            std::fs::write(&path, b"fixture").unwrap();
            grants.grant(&path).unwrap();
        }
        grants.grant(&first).unwrap();
        let newest = dir.path().join("newest");
        std::fs::write(&newest, b"fixture").unwrap();
        grants.grant(&newest).unwrap();
        assert!(grants.authorised_path(first.to_str().unwrap()).is_ok());
        assert!(grants.authorised_path(first.to_str().unwrap()).is_ok());
        assert!(grants
            .authorised_path(dir.path().join("1").to_str().unwrap())
            .is_err());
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
    Ok(report)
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
    app: AppHandle,
    grants: State<'_, DialogGrants>,
    kind: ImportPickKind,
) -> CmdResult<Option<String>> {
    use tauri_plugin_dialog::DialogExt as _;

    let (title, filter_name, extensions) = import_pick_dialog(kind);

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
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

    // Granted before the path is handed over, so the renderer never holds a
    // string no import command will accept.
    grants
        .grant_selection(&path, matches!(kind, ImportPickKind::OpenWhisprDatabase))
        .map_err(|e| fail("could not resolve the chosen path", e))?;

    // The display string is recorded alongside its canonical target: the
    // screen shows this path to the person who picked it and derives the note
    // title from its file name, and Windows' verbatim `\\?\C:\...` form is not
    // something to put in front of anyone. `grant` already refused lossy names.
    Ok(Some(path.display().to_string()))
}
