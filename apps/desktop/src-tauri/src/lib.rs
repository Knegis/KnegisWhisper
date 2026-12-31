//! The KnegisWhisper desktop shell.
//!
//! This entry point creates windows and registers plugins and commands.
//! Desktop modules also coordinate recording, summary generation, model
//! downloads and background workers. The kw-* crates own the reusable
//! state machines, provider clients, process helpers and durable storage.
//!
//! Setup opens the database, creates the tray and overlay, and registers
//! hotkeys locally. The automatic update check is the one network exception:
//! it starts 15 seconds after setup unless switched off. Provider connection
//! tests are explicitly invoked by the user, never run at startup.
//! See `docs/NETWORK_BOUNDARY.md`.

mod activity;
mod audio_level;
mod automation;
mod autostart;
mod binary_locator;
mod calendar;
mod calendar_clients;
mod commands;
mod diagnostics;
mod diarization;
mod dictation;
mod earlier_models;
mod gguf_check;
mod integrations;
mod interrupted_downloads;
mod known_voices;
mod known_voices_native;
mod vocabulary;
mod voice_runtime;
#[doc(hidden)]
pub mod voice_worker;
// Test-only: it renders `apps/desktop/src/generated/ipc-types.ts` and asserts
// the committed copy still matches the Rust types. Nothing at runtime calls it.
mod capture_interlock;
mod development_profile;
#[cfg(test)]
mod ipc_types;
mod job_worker;
mod local_api;
mod local_asr;
mod local_llm;
mod local_model;
mod logging;
mod media;
mod media_job;
mod meeting;
mod meeting_window;
mod microphone_check;
mod overlay;
mod persistent_overlay;
mod picked_input;
mod processing;
mod quit;
mod reasoning;
mod recording_attach;
mod recordings;
mod semantic;
mod sharing;
mod sherpa_stream;
mod shortcuts;
mod single_instance;
mod speaker_labels;
mod speech_install;
#[doc(hidden)]
pub mod startup_failure;
mod state;
mod summaries;
mod transcribed_by;
mod transcript_words;
mod tray;
mod update_window;
mod updater;
mod window_ipc;
mod window_placement;

use anyhow::Context as _;
use tauri::Manager as _;

use state::AppState;

/// Say so in the terminal when nothing is serving the frontend.
///
/// A development build loads the window from the Vite dev server rather than
/// from bundled files, so `cargo run` on its own produces an application whose
/// window says only "can't reach this page" — the webview's own error, which
/// names neither the cause nor the fix. The Rust side starts perfectly and logs
/// as if all were well, which is the worst combination: two honest components
/// and no diagnosis. This is that diagnosis.
///
/// Loopback only, and only in a debug build. The URL comes from
/// `tauri.conf.json` via the runtime config rather than being repeated here, so
/// changing the dev port cannot make this message wrong.
#[cfg(debug_assertions)]
fn warn_if_nothing_serves_the_frontend(app: &tauri::App) {
    use std::net::{TcpStream, ToSocketAddrs as _};
    use std::time::Duration;

    // Absent in a bundled build, where the frontend is on disk.
    let Some(url) = app.config().build.dev_url.as_ref() else {
        return;
    };

    let host = url.host_str().unwrap_or("127.0.0.1");
    let port = url.port_or_known_default().unwrap_or(80);

    let reachable = format!("{host}:{port}")
        .to_socket_addrs()
        .into_iter()
        .flatten()
        .any(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok());

    if !reachable {
        tracing::warn!(
            dev_url = %url,
            "nothing is serving the frontend, so the window will show \"can't reach this page\". \
             `cargo run` starts only the Rust half of the application. Run `npm run tauri:dev` \
             from apps/desktop instead, or leave `npm run dev` running there in another terminal."
        );
    }
}

#[cfg(all(test, windows, debug_assertions, feature = "tauri-test"))]
mod benchmark;

#[derive(Clone, Copy)]
enum Launch {
    Interactive,
    #[cfg(all(test, windows, debug_assertions, feature = "tauri-test"))]
    Isolated,
}

/// The folder for temporary audio before 2026-11-12 (`e051ba2`).
fn old_audio_dir() -> std::path::PathBuf {
    kw_storage::paths::data_dir().join("audio")
}

fn setup(app: &mut tauri::App, launch: Launch) -> Result<(), Box<dyn std::error::Error>> {
    let interactive = matches!(launch, Launch::Interactive);
    // Before anything that touches the data folder. The plugin above
    // lets a second copy through if it arrives before the first has
    // made its signalling window; this does not (`single_instance.rs`).
    match single_instance::claim(&kw_storage::paths::data_dir()) {
        single_instance::Claim::Held(lock) => {
            app.manage(lock);
            match kw_storage::paths::audio_temp_dir() {
                Ok(dir) => {
                    kw_transcription_core::scratch::remove_abandoned(&dir);
                    if let Err(e) = picked_input::clean_abandoned_databases(&dir) {
                        tracing::warn!(%e, "could not clean interrupted private database snapshots");
                    }
                }
                Err(e) => tracing::warn!(%e, "could not open the folder for temporary audio"),
            }
            // Where temporary audio was before `audio_temp_dir` was private.
            // Nothing writes there now, so nothing else ever removes it.
            kw_transcription_core::scratch::remove_abandoned(&old_audio_dir());
            interrupted_downloads::clean_up();
        }
        single_instance::Claim::Taken => {
            tracing::warn!(
                "another copy of KnegisWhisper is using this data folder; this one is exiting"
            );
            app.handle().cleanup_before_exit();
            std::process::exit(0);
        }
        single_instance::Claim::Unknown(error) => {
            #[cfg(unix)]
            return Err(std::io::Error::other(format!(
                "Could not secure the profile lock: {error}"
            ))
            .into());
            #[cfg(not(unix))]
            tracing::warn!(%error, "could not lock the data folder; starting without the lock");
        }
    }

    // First, because it explains a symptom the user is already looking
    // at by the time the rest of this finishes.
    #[cfg(debug_assertions)]
    warn_if_nothing_serves_the_frontend(app);

    let handle = app.handle().clone();

    // Opening the database is the one thing that must succeed before the
    // application is usable, so it is awaited here and a failure aborts
    // startup with a readable message rather than leaving every command
    // erroring later.
    let state = tauri::async_runtime::block_on(AppState::open())?;

    let bindings = tauri::async_runtime::block_on(commands::load_bindings(&state))
        .map_err(|e| anyhow::anyhow!(e))
        .context("could not read the configured hotkeys")?;

    let db = state.db().clone();
    tauri::async_runtime::block_on(kw_notes_core::recordings::ownership::recover_copies(
        db.pool(),
        state.recording_directory(),
    ))?;
    app.manage(
        tauri::async_runtime::block_on(sharing::SharingRuntime::recover(&state))
            .map_err(|e| anyhow::anyhow!(e))?,
    );
    let credentials = state.credentials_arc();
    // Cloned before it is moved into the dictation runtime below.
    let meeting_credentials = std::sync::Arc::clone(&credentials);
    let calendar_credentials = std::sync::Arc::clone(&credentials);
    let policy = state.policy().clone();
    // Cloned before `policy` is moved into the dictation runtime below.
    let meeting_policy = policy.clone();
    let calendar_policy = policy.clone();
    let portal_enabled = cfg!(target_os = "linux")
        && tauri::async_runtime::block_on(kw_storage::settings::get::<bool>(
            state.db().pool(),
            "hotkey.usePortal",
        ))
        .ok()
        .flatten()
        .unwrap_or(false);
    app.manage(state.clone());

    // Local transcription. The catalogue is parsed here so a malformed
    // config/sidecars.json is a startup message rather than a surprise
    // on the first dictation.
    let local = std::sync::Arc::new(
        local_model::LocalTranscription::new(
            policy.clone(),
            // So long recordings can find their speech first
            // (KNEG-404). Checked against its pin once, here.
            local_model::bundled_vad_model(app.path().resource_dir().ok().as_deref()),
        )
        .map_err(|e| anyhow::anyhow!(e))
        .context("could not load config/sidecars.json")?,
    );

    local.recover_interrupted_installs();

    // The streaming model server behind the `local-streaming` meeting
    // provider. Not started here -- a 630 MB model held from launch for
    // a user who never records a meeting is a cost nobody asked for --
    // but reaped here, beside the others, before any port is allocated.
    let stream = std::sync::Arc::new(
        sherpa_stream::SherpaStream::new()
            .map_err(|e| anyhow::anyhow!(e))
            .context("could not load config/sidecars.json")?,
    );

    // Before anything asks for a port: a previous run that crashed may
    // have left a server holding one.
    tauri::async_runtime::block_on(local.reap_stale());
    tauri::async_runtime::block_on(stream.reap_stale());

    let shared = local.shared();

    // How dictation and media import start the server again when it has
    // gone out from under them. Built here because it needs both the
    // runtime and the database, and neither path holds the other.
    let revive = local_model::revive_handle(&local, &db);

    // The other local engine. No process and no port -- a selection and
    // a one-shot CLI -- so there is nothing to reap and nothing to
    // start, only a remembered choice to read back. See `local_asr`'s
    // module doc on why only one of the two is ever selected.
    let asr = std::sync::Arc::new(
        local_asr::LocalAsr::new(policy.clone())
            .context("could not load config/sidecars.json for local ASR")?,
    );
    tauri::async_runtime::block_on(asr.restore(&db));
    let sherpa_selection = asr.selection();
    app.manage(std::sync::Arc::clone(&asr));

    // Media import: audio, video and url import all end by going
    // through the existing transcription route, so this needs exactly
    // the handles that route does. Cloned before `credentials` and
    // `policy` are moved into the dictation runtime below.
    let media_import = std::sync::Arc::new(
        media::MediaImportRuntime::new(
            policy.clone(),
            std::sync::Arc::clone(&credentials),
            std::sync::Arc::clone(&shared.port),
            std::sync::Arc::clone(&shared.model),
            asr.selection(),
            std::sync::Arc::clone(&revive),
            shared.speech.clone(),
            shared.users.clone(),
            db.clone(),
        )
        .map_err(|e| anyhow::anyhow!(e))
        .context("could not load config/sidecars.json for media import")?,
    );
    app.manage(std::sync::Arc::clone(&media_import));

    // The route survives a restart; the server process does not. Bring
    // back whichever model the user was last dictating with, in the
    // background so the window does not wait for a model to load.
    local_model::resume_last_used(&local, &db);

    app.manage(std::sync::Arc::clone(&local));

    // Local text generation. Same lifecycle, one more sidecar. Nothing
    // starts here: the model is gigabytes and starting it uninvited
    // would be several of them resident before anyone asked.
    let llm = std::sync::Arc::new(
        local_llm::LocalLlm::new(policy.clone())
            .map_err(|e| anyhow::anyhow!(e))
            .context("could not prepare the local text-generation server")?,
    );
    tauri::async_runtime::block_on(llm.reap_stale());
    // Before summaries and cleanup read their settings: a model its provider
    // has shut down only fails, and cleanup hides the failure.
    tauri::async_runtime::block_on(reasoning::retire_saved_models(&db));
    summaries::start(handle.clone(), state.clone(), std::sync::Arc::clone(&llm));
    // Speaker labels on saved meeting notes. A job the last run left
    // unfinished is marked interrupted here, never started again.
    speaker_labels::start(handle.clone(), state.clone());
    let llm_endpoint = llm.endpoint();
    app.manage(std::sync::Arc::clone(&llm));
    // Search by meaning (KNEG-73). The worker does nothing until it is turned
    // on and its model is installed; its server starts only then.
    app.manage(std::sync::Arc::new(
        semantic::Semantic::new(policy.clone())
            .map_err(|e| anyhow::anyhow!(e))
            .context("could not prepare search by meaning")?,
    ));
    semantic::start(handle.clone());

    let session = std::sync::Arc::new(dictation::DictationRuntime::build(
        handle.clone(),
        db.clone(),
        credentials,
        policy,
        dictation::LocalTargets {
            transcription_port: shared.port,
            transcription_model: shared.model,
            transcription_sherpa: sherpa_selection,
            transcription_revive: revive,
            transcription_switching: shared.switching,
            transcription_users: shared.users,
            generation: llm_endpoint,
            generation_start: std::sync::Arc::new(local_llm::StartForCleanup::new(
                llm,
                handle.clone(),
            )),
        },
        // Off until `reasoning::apply_at_startup` fills it, and off
        // for good if the user has never switched cleanup on. The raw
        // transcript is a correct answer; a half-configured cleanup
        // that silently does nothing is not.
        std::sync::Arc::new(std::sync::RwLock::new(None)),
    ));

    // The route survives a restart. Bring it back, in the background:
    // the window should not wait on a settings read.
    reasoning::apply_at_startup(&session, &db);
    // So does the microphone (KNEG-341). Read before the first
    // dictation can start: it is one settings row.
    tauri::async_runtime::block_on(session.restore_device());

    app.manage(session);
    // The Meetings page's "Test microphone": one at a time (KNEG-364).
    app.manage(microphone_check::MicrophoneChecks::default());

    // Meetings. Nothing starts here and nothing is scheduled: a meeting
    // begins only when somebody presses the button, which is what "the
    // user must know it is recording" means in practice.
    // The notification window, hidden. Created at startup rather than on
    // demand: one created at the moment a meeting is detected would
    // appear a second late and, on Windows, would steal focus while its
    // webview initialised.
    app.manage(meeting::indicator::Panel::default());
    meeting_window::initialize(&handle);
    match meeting_window::create(&handle) {
        Ok(window) => {
            let status = meeting_window::apply_treatments(&window);
            tracing::info!(
                capture_exclusion = ?status.capture_exclusion,
                non_activating = ?status.non_activating,
                "meeting notification window ready"
            );
        }
        Err(err) => tracing::error!(
            error = %err,
            "no meeting notification window, so a recording meeting will have no                      indicator of its own"
        ),
    }

    // Create the update notice hidden so showing it later neither lags
    // nor steals focus while a webview initialises. Window creation is
    // local; the automatic checker below waits 15 seconds and sends
    // only when enabled and due. See updater.rs for its daily schedule.
    match update_window::create(&handle) {
        Ok(window) => {
            let status = update_window::apply_treatments(&window);
            tracing::info!(
                capture_exclusion = ?status.capture_exclusion,
                non_activating = ?status.non_activating,
                "update notification window ready"
            );
        }
        Err(err) => tracing::error!(
            error = %err,
            "could not create the update notification window"
        ),
    }
    app.manage(updater::LastCheck::default());
    if interactive {
        updater::start_automatic(handle.clone(), state.clone());
    }

    // Empty at startup, and only `pick_import_file` ever adds to it:
    // the three commands that take a file path refuse anything this
    // set does not hold. See `commands::DialogGrants`.
    app.manage(commands::DialogGrants::default());

    let notes_draft = std::sync::Arc::new(meeting::draft::NotesDraft::default());
    app.manage(std::sync::Arc::clone(&notes_draft));
    let meetings = std::sync::Arc::new(meeting::MeetingRuntime::new(
        handle.clone(),
        db.clone(),
        meeting_policy,
        meeting_credentials,
        local.shared(),
        // So Start can bring the server up for the `local` provider,
        // whatever dictation is routed to (KNEG-387).
        local_model::meeting_revive_handle(&local, &db),
        // So a model chosen for meetings is loaded, and dictation's put
        // back afterwards.
        local_model::MeetingServer::new(&local, &db),
        // So the whole-recording pass uses the engine dictation uses.
        asr.selection(),
        std::sync::Arc::clone(&stream),
        notes_draft,
    ));
    // Polls the process table while idle and offers to record a meeting
    // in progress. There is no path from it to `start` without a click.
    meetings.watch();
    app.manage(meetings);
    app.manage(std::sync::Arc::clone(&stream));

    // Calendars. Nothing here reaches the network either: connecting an
    // account and manual sync are explicit clicks; Meetings opening can
    // request a throttled sync. Construction starts no calendar work.
    let calendar_handle = app.handle().clone();
    let calendars = std::sync::Arc::new(
        calendar::CalendarRuntime::new(db.clone(), calendar_credentials, calendar_policy)
            .with_account_confirmation(app.handle().clone())
            .with_notifier(std::sync::Arc::new(move || {
                use tauri::Emitter;
                let _ = calendar_handle.emit(calendar::CHANGED_EVENT, ());
            })),
    );
    app.manage(calendars);

    // Off unless the user has switched it on. See local_api.rs.
    tauri::async_runtime::block_on(kw_notes_core::correction::interrupt(db.pool()))?;
    tauri::async_runtime::block_on(kw_storage::activity::interrupt_downloads(db.pool()))?;
    tauri::async_runtime::block_on(kw_storage::jobs::interrupt_unfinished(db.pool()))?;
    tauri::async_runtime::block_on(media_import.recover_jobs())?;
    for audio in [
        kw_storage::paths::audio_temp_dir().ok(),
        Some(old_audio_dir()),
    ]
    .into_iter()
    .flatten()
    {
        tauri::async_runtime::block_on(automation::clean_job_scratch(&db, &audio.join("import")));
    }
    let uploads = kw_storage::paths::database_path().with_file_name("api-uploads");
    automation::clean_uploads(&uploads);
    let api = std::sync::Arc::new(local_api::LocalApiRuntime::new(db).with_runtime(
        std::sync::Arc::new(automation::DesktopRuntime::new(handle.clone())),
        uploads,
    ));
    tauri::async_runtime::block_on(api.start_if_enabled());
    app.manage(api);

    if interactive {
        tray::create(&handle).context("could not create the tray icon")?;
    }

    // The overlay is created up front so its capture-exclusion state is
    // a fact about a real window by the time the user opens settings,
    // rather than a prediction. Restore the chosen presentation next.
    persistent_overlay::initialize(&handle);
    match overlay::create(&handle) {
        Ok(window) => {
            let status = overlay::apply_treatments(&window);
            if interactive {
                if let Err(error) = persistent_overlay::reconcile(&handle, true) {
                    tracing::warn!(%error, "could not restore microphone overlay");
                }
            }
            tracing::info!(
                capture_exclusion = ?status.capture_exclusion,
                non_activating = ?status.non_activating,
                "overlay ready"
            );
        }
        Err(err) => {
            // Not fatal. The dashboard still works; the settings screen
            // will report the overlay as absent.
            tracing::error!(error = %err, "could not create the overlay window");
        }
    }

    // Held in state so a settings change replaces the hook rather than
    // trying to install a second one, which Windows refuses.
    let hooks = std::sync::Arc::new(shortcuts::Hooks::new(portal_enabled));
    let registrations = if interactive {
        shortcuts::register_all(&handle, &bindings, &hooks)
    } else {
        Vec::new()
    };
    app.manage(std::sync::Arc::clone(&hooks));
    let live = registrations.iter().filter(|r| r.is_live()).count();
    tracing::info!(live, total = registrations.len(), "hotkeys registered");

    // Tauri creates configured windows before calling this setup hook.
    // Open the dashboard only after its commands have all their state:
    // Dictation calls `hotkeys` as soon as its webview loads.
    let main = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .ok_or_else(|| anyhow::anyhow!("main window is missing from the configuration"))?;
    let builder = tauri::WebviewWindowBuilder::from_config(&handle, main)
        .context("could not configure the main window")?;
    #[cfg(all(test, windows, debug_assertions, feature = "tauri-test"))]
    let builder = if interactive {
        builder
    } else {
        builder.on_document_title_changed(benchmark::title_changed)
    };
    #[cfg(all(windows, debug_assertions))]
    let builder = if kw_notes_core::known_voices::preview_build() {
        builder.title("KnegisWhisper - Known voices preview")
    } else {
        builder
    };
    builder
        .build()
        .context("could not create the main window")?;

    Ok(())
}

/// Build and run the application.
///
/// A failed build returns an error for `main` to report. A failed setup is
/// reported inside the setup hook and exits with code 1. On a normal run this
/// function does not return: the event loop exits the process.
pub fn run() -> anyhow::Result<()> {
    let context = tauri::generate_context!();
    let _isolated_profile = development_profile::prepare(&context.config().identifier)?;
    #[cfg(all(windows, debug_assertions))]
    if kw_notes_core::known_voices::preview_build() && _isolated_profile.is_none() {
        anyhow::bail!("Known voices preview requires an isolated KW_AUTOMATION_PROFILE.");
    }
    #[cfg(unix)]
    kw_security::private_directory::prepare_profile(
        &kw_storage::paths::data_dir(),
        kw_storage::paths::debug_profile().is_none(),
    )?;
    // Before anything is written there. It can fail without ending the start
    // (KNEG-709); `diagnostics` reads the state again and says so on screen.
    #[cfg(windows)]
    let data_folder =
        kw_security::private_directory::restrict_profile(&kw_storage::paths::data_dir());
    logging::init();
    #[cfg(windows)]
    if !data_folder.is_confirmed() {
        tracing::warn!(state = %data_folder.explain(), "the data folder is not limited to this account");
    }
    // Opened now, so that it is held from the start. Only local models need it,
    // so a failure is no reason to stop: each use tries again and says why.
    if let Err(error) = kw_storage::paths::model_cache_dir() {
        tracing::warn!(%error, "the folder for local models can't be used");
    }

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "starting"
    );

    let mut builder = tauri::Builder::default();
    // First, so a second launch ends here: before any other plugin, and before
    // `setup`, which reaps model servers, marks unfinished work interrupted and
    // clears scratch files on the assumption that nothing else is running.
    if single_instance::shows_the_running_copy(kw_storage::paths::debug_profile().is_some()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tracing::info!("a second copy was started; showing this one");
            tray::show_dashboard(app);
        }));
    }

    desktop(builder, context, Launch::Interactive)
        .context("the application could not be built")?
        .run(|app, event| {
            if matches!(
                &event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                app.state::<sharing::SharingRuntime>().close();
            }
            automation::on_event(app, event);
        });
    Ok(())
}

fn desktop(
    builder: tauri::Builder<tauri::Wry>,
    context: tauri::Context<tauri::Wry>,
    launch: Launch,
) -> tauri::Result<tauri::App> {
    builder
        .register_asynchronous_uri_scheme_protocol(recordings::SCHEME, recordings::serve)
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Registered so `commands::note_export_to_file` can open a save dialog
        // from Rust. The renderer has no dialog permission and never sees a
        // path — see the command's doc comment.
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            // No arguments: launching at login should behave exactly like
            // launching by hand.
            None,
        ))
        .setup(move |app| match setup(app, launch) {
            Ok(()) => Ok(()),
            Err(error) if !matches!(launch, Launch::Interactive) => Err(error),
            Err(error) => {
                startup_failure::report(error.as_ref());
                // Exit directly: the run callbacks require state that a failed
                // setup may not have managed yet.
                app.handle().cleanup_before_exit();
                std::process::exit(1);
            }
        })
        .on_window_event(|window, event| {
            meeting::indicator::on_window_event(window, event);
            // Closing the dashboard hides it. Dictation is a background service;
            // quitting is done from the tray, explicitly.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    if let Err(err) = window.hide() {
                        tracing::warn!(error = %err, "could not hide the dashboard");
                    }
                    // Said once, the first time (KNEG-629).
                    tray::closed_to_tray(window.app_handle());
                }
            }
        })
        .invoke_handler(window_ipc::authorize(tauri::generate_handler![
            diagnostics::diagnostics,
            commands::home_titles_hidden,
            commands::home_set_titles_hidden,
            commands::settings_get,
            commands::settings_set,
            processing::processing_status,
            processing::processing_set_local_only,
            commands::settings_keys,
            commands::hotkeys,
            commands::hotkey_set_portal,
            commands::hotkey_set,
            commands::hotkey_set_mode,
            shortcuts::hotkey_capture_start,
            shortcuts::hotkey_capture_end,
            autostart::autostart_get,
            autostart::autostart_set,
            commands::setup_guide_pending,
            commands::setup_guide_dismiss,
            commands::history,
            commands::history_delete,
            commands::history_clear,
            commands::history_enabled,
            commands::history_set_enabled,
            commands::history_keep_raw_text,
            commands::history_set_keep_raw_text,
            commands::providers,
            commands::credential_slots,
            commands::provider_credential_set,
            commands::provider_credential_present,
            commands::probe_providers,
            summaries::summary_settings_get,
            summaries::summary_readiness_get,
            summaries::summary_settings_set,
            summaries::note_summary_get,
            summaries::note_summary_generate,
            summaries::note_summary_cancel,
            summaries::note_summary_update,
            summaries::note_summary_export,
            speaker_labels::note_speaker_labels_get,
            speaker_labels::note_speaker_labels_retry,
            speaker_labels::note_speaker_labels_dismiss,
            reasoning::reasoning_status,
            reasoning::reasoning_set_cleanup,
            reasoning::enterprise_config_set,
            reasoning::enterprise_config_clear,
            commands::import_openwhispr,
            commands::pick_import_file,
            commands::release_import_files,
            commands::notes_list,
            commands::notes_list_summaries,
            commands::notes_counts,
            commands::notes_get_summary,
            commands::notes_search,
            commands::notes_get,
            commands::notes_create,
            commands::notes_update,
            commands::notes_set_folder,
            commands::notes_set_participants,
            speech_install::speech_installations,
            commands::people_list,
            commands::people_page,
            commands::notes_trash,
            commands::notes_restore,
            commands::notes_delete_forever,
            commands::notes_trash_list,
            commands::notes_empty_trash,
            commands::note_recording_get,
            commands::note_recording_state,
            commands::note_recording_retry_deletion,
            commands::note_recording_attach_from_dialog,
            commands::note_transcript_rows,
            commands::note_speaker_rename,
            commands::note_lines_set_speaker,
            known_voices::known_voices_status,
            known_voices::known_voices_set_enabled,
            known_voices::known_voice_enroll,
            known_voices::known_voice_rename,
            known_voices::known_voice_delete,
            known_voices::known_voices_repair,
            commands::note_speaker_suggestions,
            commands::folders_list,
            commands::folder_create,
            commands::folder_delete,
            commands::note_export,
            commands::note_export_to_file,
            sharing::folder_share_preview,
            sharing::folder_share_export,
            sharing::folder_share_pick_import,
            sharing::folder_share_status,
            sharing::folder_share_import,
            sharing::folder_share_cancel,
            sharing::folder_share_dismiss,
            sharing::folder_share_show_export,
            dictation::dictation_state,
            dictation::dictation_route,
            dictation::dictation_use_local,
            dictation::dictation_local_language,
            dictation::dictation_set_local_language,
            dictation::dictation_set_cloud_provider,
            dictation::dictation_toggle,
            dictation::dictation_pending_paste,
            dictation::dictation_kept_recording,
            dictation::dictation_retry,
            dictation::overlay_toggle,
            persistent_overlay::overlay_preferences,
            persistent_overlay::overlay_preferences_set,
            persistent_overlay::overlay_position_reset,
            persistent_overlay::overlay_drag,
            persistent_overlay::overlay_message,
            dictation::dictation_cancel,
            dictation::dictation_set_device,
            dictation::dictation_device,
            dictation::input_devices,
            microphone_check::microphone_check,
            dictation::insertion_supported,
            local_model::local_server_health,
            local_model::local_model_status,
            local_model::setup::speech_setup_options,
            local_model::local_model_install,
            local_model::local_server_start,
            local_model::local_server_stop,
            local_model::local_server_refresh,
            local_asr::sherpa_status,
            local_asr::sherpa_install_model,
            local_asr::sherpa_use_model,
            local_asr::sherpa_use_stream_model,
            diarization::diarization_status,
            diarization::diarization_install_model,
            diarization::diarization_set_enabled,
            local_api::local_api_status,
            local_api::local_api_start,
            local_api::local_api_stop,
            integrations::cli_status,
            integrations::mcp_status,
            local_llm::local_llm_status,
            semantic::semantic_status,
            semantic::semantic_set_enabled,
            semantic::semantic_install,
            semantic::semantic_remove,
            semantic::semantic_search_reset,
            semantic::semantic_search,
            local_llm::local_llm_install,
            local_llm::local_llm_start,
            local_llm::local_llm_stop,
            local_llm::local_llm_recheck_model,
            local_llm::local_llm_refresh_server,
            media::media_import_status,
            media::media_import_snapshot,
            media::media_import_install_sidecar,
            media::media_import_audio,
            media::media_import_video,
            meeting::meeting_providers,
            activity::activity_snapshot,
            meeting::correction::meeting_recognition_status,
            meeting::correction::meeting_recognition_start,
            meeting::correction::meeting_recognition_cancel,
            meeting::correction::meeting_recognition_review,
            meeting::correction::meeting_recognition_accept,
            meeting::language::meeting_change_language,
            meeting::meeting_status,
            meeting::meeting_recoverable_recordings,
            meeting::meeting_recover_recording,
            meeting::meeting_delete_recording,
            meeting::indicator::meeting_panel_minimize,
            meeting::indicator::meeting_panel_register,
            meeting::indicator::meeting_indicator_ack,
            meeting::indicator::meeting_notes_flush_ack,
            meeting::draft::meeting_notes_stage,
            meeting::draft::meeting_notes_update,
            meeting::draft::meeting_pending_draft,
            meeting::draft::meeting_notes_get,
            meeting_window::meeting_notification_placement_save,
            meeting_window::meeting_notification_placement_reset,
            meeting::meeting_start,
            meeting::meeting_accept_offer,
            meeting::meeting_set_calendar,
            meeting::meeting_stop,
            meeting::meeting_notes_focus,
            meeting::meeting_cancel,
            meeting::meeting_dismiss,
            meeting::meeting_set_prompt,
            meeting::meeting_detect_lists,
            meeting::meeting_set_detect_lists,
            meeting::meeting_language,
            meeting::meeting_set_language,
            meeting::meeting_provider,
            meeting::meeting_set_provider,
            meeting::meeting_local_model,
            meeting::meeting_set_local_model,
            meeting::meeting_delete_recordings,
            meeting::meeting_set_delete_recordings,
            vocabulary::vocabulary_list,
            vocabulary::vocabulary_update,
            vocabulary::vocabulary_edit,
            vocabulary::vocabulary_delete,
            vocabulary::vocabulary_restore,
            vocabulary::vocabulary_review,
            meeting::meeting_keyterms,
            meeting::meeting_set_keyterms,
            meeting::meeting_review_config,
            updater::update_check,
            updater::update_check_last,
            updater::update_dismiss,
            updater::update_open_release,
            updater::update_preferences,
            updater::update_set_automatic,
            calendar::calendar_status,
            calendar::calendar_upcoming,
            calendar::meeting_calendar_candidates,
            calendar::calendar_sync_if_stale,
            calendar::calendar_set_client_id,
            calendar::calendar_set_custom_client,
            calendar::calendar_connect,
            calendar::calendar_cancel_connect,
            calendar::calendar_remove_leftover,
            calendar::calendar_retry_cleanup,
            calendar::calendar_disconnect,
            calendar::calendar_sync,
            calendar::calendar_set_selected,
        ]))
        .build(context)
}

#[cfg(all(test, feature = "tauri-test", target_os = "windows"))]
mod meeting_progress_native_test;
#[cfg(all(test, windows, feature = "tauri-test"))]
mod recording_state_native_test;
#[cfg(all(test, windows, feature = "tauri-test"))]
mod shortcut_native_test;
#[cfg(all(test, windows, feature = "tauri-test"))]
mod summary_native_test;
#[cfg(all(test, windows, feature = "tauri-test"))]
mod window_ipc_native_test;
