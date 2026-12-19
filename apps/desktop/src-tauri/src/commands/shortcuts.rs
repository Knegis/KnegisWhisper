//! Inspect and change hotkeys, including portal and keyboard layout differences.

use super::*;

/// An action nothing in the application handles, and the sentence saying so.
///
/// Reported per action rather than per accelerator because that is the shape of
/// the fact. Nothing about the accelerator is wrong; there is no handler behind
/// it, and typing a different chord would not change that.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UnhandledAction {
    pub action: HotkeyAction,
    pub reason: String,
}

/// One action's hotkeys, classified, with any problems spelled out.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyReport {
    pub registrations: Vec<crate::shortcuts::RegistrationReport>,
    pub portal_supported: bool,
    pub portal_enabled: bool,
    pub bindings: Vec<Binding>,
    /// Accelerators claimed by more than one action.
    pub conflicts: Vec<hotkey::Conflict>,
    /// Actions that are dead because nothing handles them, with the reason.
    /// Registration outcome is reported separately by
    /// [`crate::shortcuts::RegistrationReport::is_live`].
    pub unhandled: Vec<UnhandledAction>,
    /// Hotkeys that work and also fire when the user meant something else.
    ///
    /// A caution means the hotkey works and also fires at times nobody asked
    /// for. Today the sources are AltGr and modifier-only prefix chords.
    pub cautions: Vec<hotkey::Caution>,
}

/// Save the opt-in Linux backend choice. Applied only at the next startup.
#[tauri::command]
pub async fn hotkey_set_portal(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    if !cfg!(target_os = "linux") {
        return Err("Desktop portal shortcuts are only available on Linux.".into());
    }
    settings::set(state.db().pool(), "hotkey.usePortal", &enabled)
        .await
        .map_err(|e| fail("could not save the shortcut backend", e))
}

/// Read the configured hotkeys and say what will actually work.
///
/// This is where the modifier-only problem surfaces: upstream's default
/// dictation hotkey is `Control+Super`, which no cross-platform shortcut API can
/// register. Reporting it as configured would leave the user pressing a dead
/// key, so it comes back as a problem with an explanation.
#[tauri::command]
pub async fn hotkeys(
    state: State<'_, AppState>,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyReport> {
    let mut report = report_for(load_bindings(&state).await?);
    report.registrations = hooks.reports();
    report.portal_enabled = hooks.portal_enabled;
    Ok(report)
}

/// Build the report from bindings that have already been loaded.
///
/// Split from the command so a test can reach it. The command takes Tauri state;
/// the interesting part — which actions are dead, and whether the reason is the
/// user's to fix — has nothing to do with Tauri, and leaving it inside the
/// command is what made it untested.
pub(super) fn report_for(bindings: Vec<Binding>) -> HotkeyReport {
    report_with_layout(bindings, &kw_platform::keyboard_layout::altgr())
}

/// [`report_for`], with the keyboard layout supplied.
///
/// Injected for the reason the parity gate injects `readComponent`: the
/// interesting half is which accelerators an AltGr layout makes dangerous, and
/// a test that could only assert it on a machine whose layout happens to have
/// AltGr would pass here and prove nothing in CI, which is Linux.
pub(super) fn report_with_layout(
    bindings: Vec<Binding>,
    altgr: &kw_platform::keyboard_layout::AltGr,
) -> HotkeyReport {
    let conflicts = hotkey::conflicts(&bindings);
    // Two kinds, kept separate because they are different facts about the same
    // chord and either can hold without the other: AltGr depends on the layout,
    // and being a prefix depends only on the chord having two keys.
    let mut cautions = hotkey::cautions(&bindings, altgr);
    cautions.extend(hotkey::prefix_cautions(&bindings));

    // Asked of the registration module rather than recomputed, because that is
    // the module that decides. `Binding::has_registrable` can only speak about
    // the accelerator: it says chat agent's `Control+Shift+Space` is
    // registrable, and it is right about the accelerator and says nothing about
    // the hotkey.
    let unhandled: Vec<UnhandledAction> = hotkey::ALL_ACTIONS
        .into_iter()
        .filter_map(|action| {
            crate::shortcuts::unhandled_reason(action).map(|reason| UnhandledAction {
                action,
                reason: reason.to_owned(),
            })
        })
        .collect();

    HotkeyReport {
        registrations: Vec::new(),
        portal_supported: cfg!(target_os = "linux"),
        portal_enabled: false,
        bindings,
        conflicts,
        unhandled,
        cautions,
    }
}

/// Load every action's binding from settings, falling back to the default.
pub async fn load_bindings(state: &AppState) -> CmdResult<Vec<Binding>> {
    let mut bindings = Vec::with_capacity(hotkey::ALL_ACTIONS.len());

    for action in hotkey::ALL_ACTIONS {
        let stored: String = settings::get_or(
            state.db().pool(),
            &action.settings_key(),
            action.default_accelerator().to_owned(),
        )
        .await
        .map_err(|e| fail("could not read a hotkey setting", e))?;

        // The shipped default, spelled by the type rather than written out
        // here, so the one place that decides what ships is `HotkeyMode`'s
        // `Default` and the reasoning next to it.
        let mode: String = settings::get_or(
            state.db().pool(),
            &action.mode_settings_key(),
            HotkeyMode::default().id().to_owned(),
        )
        .await
        .map_err(|e| fail("could not read a hotkey mode setting", e))?;

        bindings.push(Binding::from_stored(
            action,
            &stored,
            HotkeyMode::from_stored(&mode),
        ));
    }

    Ok(bindings)
}

/// What changing one action's hotkey actually achieved.
///
/// `binding` is what was stored and how it classifies; `registrations` is what
/// the platform said when asked to take it. Both, because they fail
/// independently: a well-formed accelerator can still be refused because another
/// application owns it, and reporting "saved" for that is the kind of confident
/// success this project treats as a defect.
#[derive(Debug, Clone, serde::Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyChange {
    pub binding: Binding,
    pub registrations: Vec<crate::shortcuts::Registration>,
    /// True when at least one accelerator for this action is now live.
    pub live: bool,
    /// What this hotkey will *also* do. Returned here as well as from
    /// [`hotkeys`] because the moment to learn that `Control+Alt` is AltGr is
    /// when you press Set, not the next time the screen is opened.
    pub cautions: Vec<hotkey::Caution>,
}

/// Change one action's hotkey.
///
/// Returns the classification of what was saved *and* whether the platform took
/// it, so the UI can immediately distinguish a modifier-only accelerator from
/// one another application already owns.
#[tauri::command]
pub async fn hotkey_set(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: String,
    accelerators: String,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyChange> {
    // Fail closed on an unknown action id rather than defaulting to dictation.
    if crate::shortcuts::capture_active(&app) {
        return Err("Finish recording the shortcut before saving it.".into());
    }
    let action = HotkeyAction::from_id(&action)
        .ok_or_else(|| format!("{action:?} is not a hotkey action"))?;

    let canonical = hotkey::serialize_list(&hotkey::parse_list(&accelerators));
    settings::set(state.db().pool(), &action.settings_key(), &canonical)
        .await
        .map_err(|e| fail("could not save the hotkey", e))?;

    // Applied now, not at the next launch. Saving a shortcut and then requiring
    // a restart before it does anything makes it impossible to tell "I typed the
    // accelerator wrongly" from "the platform refused it" — and the whole point
    // of returning the classification is to let the user find that out
    // immediately.
    //
    // Every action is re-registered rather than just this one, because
    // `unregister_all` is the only way to drop the previous binding for this
    // action and it drops the others with it.
    reapply(&app, &state, &hooks, action).await
}

/// Change whether one action is toggled or held.
///
/// A separate command from [`hotkey_set`] because it writes a separate key, and
/// the two change for different reasons — rebinding a key is not choosing
/// push-to-talk. It re-registers everything for the same reason `hotkey_set`
/// does: the mode is read at registration time by both the hook path and the
/// plugin path, so a mode saved and not applied until the next launch would be a
/// setting that lies about having taken effect.
#[tauri::command]
pub async fn hotkey_set_mode(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: String,
    mode: String,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyChange> {
    if crate::shortcuts::capture_active(&app) {
        return Err("Finish recording the shortcut before changing its mode.".into());
    }
    let action = HotkeyAction::from_id(&action)
        .ok_or_else(|| format!("{action:?} is not a hotkey action"))?;

    // Refused rather than defaulted. `HotkeyMode::from_stored` falls back for a
    // value already on disk, which is recovery; a value arriving from the
    // renderer is a request, and answering an unrecognised request with "toggle,
    // then" would report success for something that did not happen.
    let mode =
        HotkeyMode::from_id(mode.trim()).ok_or_else(|| format!("{mode:?} is not a hotkey mode"))?;

    settings::set(state.db().pool(), &action.mode_settings_key(), &mode.id())
        .await
        .map_err(|e| fail("could not save the hotkey mode", e))?;

    reapply(&app, &state, &hooks, action).await
}

/// Re-register every hotkey and report what became of `action`'s.
///
/// Shared by the two writers above so they cannot come to disagree about what a
/// change achieved. Every action is re-registered rather than just this one,
/// because `unregister_all` is the only way to drop the previous binding for one
/// action and it drops the others with it.
async fn reapply(
    app: &tauri::AppHandle,
    state: &AppState,
    hooks: &std::sync::Arc<crate::shortcuts::Hooks>,
    action: HotkeyAction,
) -> CmdResult<HotkeyChange> {
    let bindings = load_bindings(state).await?;
    let reports = crate::shortcuts::register_all(app, &bindings, hooks);
    let live = reports.iter().filter(|r| r.is_live()).count();
    tracing::info!(live, total = reports.len(), "hotkeys re-registered");

    // This action's own outcome, pulled out of the whole-set re-registration.
    // Absent only if `ALL_ACTIONS` and the stored bindings ever disagree, which
    // would be a bug rather than a state to render, so it reports as not live
    // with no results rather than inventing a success.
    let mine = reports.into_iter().find(|r| r.action == action);

    // Read back out of what was just loaded rather than rebuilt from the
    // argument. Rebuilding was fine while the only thing a writer changed was
    // the accelerator; with two keys behind one binding, rebuilding from one of
    // them means the returned binding disagrees with the one that was
    // registered about the other.
    let binding = bindings
        .into_iter()
        .find(|b| b.action == action)
        .unwrap_or_else(|| {
            Binding::from_stored(action, action.default_accelerator(), HotkeyMode::default())
        });

    let mut cautions = hotkey::cautions(
        std::slice::from_ref(&binding),
        &kw_platform::keyboard_layout::altgr(),
    );
    cautions.extend(hotkey::prefix_cautions(std::slice::from_ref(&binding)));

    Ok(HotkeyChange {
        binding,
        registrations: mine.as_ref().map(|r| r.results.clone()).unwrap_or_default(),
        live: mine.is_some_and(|r| r.is_live()),
        cautions,
    })
}
