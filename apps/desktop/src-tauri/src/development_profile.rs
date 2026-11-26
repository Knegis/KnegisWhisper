//! Select a separate database and in-memory credential store before Tauri starts.
use anyhow::{anyhow, Result};

pub(super) struct DevelopmentProfile {
    // Close all directory handles before removing a generated temporary profile.
    #[cfg(all(windows, debug_assertions))]
    _pins: [kw_security::private_directory::PrivateDirectory; 2],
    _temporary: Option<tempfile::TempDir>,
}

pub(super) fn prepare(_identifier: &str) -> Result<Option<DevelopmentProfile>> {
    let debugger = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .is_ok_and(|args| args.to_ascii_lowercase().contains("--remote-debugging"))
        || std::env::var_os("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER").is_some();
    #[cfg(not(debug_assertions))]
    {
        require_packaged_release(tauri::is_dev(), debugger)?;
        Ok(None)
    }
    #[cfg(debug_assertions)]
    {
        if !tauri::is_dev() && !debugger && std::env::var_os("KW_AUTOMATION_PROFILE").is_none() {
            return Ok(None);
        }
        let temporary;
        let profile = match std::env::var_os("KW_AUTOMATION_PROFILE") {
            Some(path) => {
                temporary = None;
                std::path::PathBuf::from(path)
            }
            None => {
                let mut builder = tempfile::Builder::new();
                builder.prefix("kw-development-");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    builder.permissions(std::fs::Permissions::from_mode(0o700));
                }
                let directory = builder.tempdir()?;
                #[cfg(windows)]
                let path = directory.path().join("data");
                #[cfg(not(windows))]
                let path = directory.path().to_owned();
                temporary = Some(directory);
                path
            }
        };
        let ordinary = kw_storage::paths::ordinary_data_dir();
        #[cfg(windows)]
        let ordinary_webview = kw_storage::paths::ordinary_webview_dir(_identifier)?;
        let excluded = &[
            ordinary.as_path(),
            #[cfg(windows)]
            ordinary_webview.as_path(),
        ];
        let profile = isolated_path(&profile, excluded)?;
        #[cfg(windows)]
        let webview = {
            let path = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").map_or_else(
                || profile.location.join("webview"),
                std::path::PathBuf::from,
            );
            let webview = isolated_path(&path, excluded)?;
            if contains_path(&webview.location, &profile.location) {
                return Err(anyhow!(
                    "Choose a WebView directory separate from the development database."
                ));
            }
            // WebView2 reads the override when the first environment is constructed.
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &webview.location);
            webview
        };
        kw_storage::paths::set_development_profile(profile.location)?;
        Ok(Some(DevelopmentProfile {
            #[cfg(windows)]
            _pins: [profile.pin, webview.pin],
            _temporary: temporary,
        }))
    }
}

#[cfg(any(not(debug_assertions), test))]
fn require_packaged_release(dev_frontend: bool, debugger: bool) -> Result<()> {
    if dev_frontend || debugger {
        return Err(anyhow!("Use a debug build and isolated profile for development frontends or WebView debugging."));
    }
    Ok(())
}

#[cfg(debug_assertions)]
struct PreparedPath {
    location: std::path::PathBuf,
    #[cfg(windows)]
    pin: kw_security::private_directory::PrivateDirectory,
}

#[cfg(debug_assertions)]
fn isolated_path(profile: &std::path::Path, excluded: &[&std::path::Path]) -> Result<PreparedPath> {
    if !profile.is_absolute() {
        return Err(anyhow!(
            "KW_AUTOMATION_PROFILE must be an absolute directory."
        ));
    }
    #[cfg(windows)]
    if !matches!(profile.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(anyhow!("Choose a development profile on a local drive."));
    }
    let ensure_separate = |selected: &std::path::Path| {
        for ordinary in excluded {
            let production = resolved_location(ordinary)?;
            if contains_path(selected, &production) || contains_path(&production, selected) {
                return Err(anyhow!(
                    "Choose a development profile outside the ordinary KnegisWhisper data directories."
                ));
            }
        }
        Ok(())
    };
    ensure_separate(&resolved_location(profile)?)?;
    #[cfg(unix)]
    kw_security::private_directory::prepare_profile(profile, false)?;
    #[cfg(windows)]
    let pin = kw_security::private_directory::PrivateDirectory::development_profile(profile)
        .map_err(anyhow::Error::msg)?;
    #[cfg(not(any(unix, windows)))]
    std::fs::create_dir_all(profile)?;
    let selected = std::fs::canonicalize(profile)?;
    ensure_separate(&selected)?;
    Ok(PreparedPath {
        location: selected,
        #[cfg(windows)]
        pin,
    })
}

#[cfg(debug_assertions)]
fn contains_path(parent: &std::path::Path, child: &std::path::Path) -> bool {
    #[cfg(not(windows))]
    {
        child.starts_with(parent)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
        let mut child = child.components();
        parent.components().all(|part| {
            child.next().is_some_and(|other| {
                let a: Vec<_> = part.as_os_str().encode_wide().collect();
                let b: Vec<_> = other.as_os_str().encode_wide().collect();
                // SAFETY: the API receives counted slices that live through the call.
                unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
            })
        })
    }
}

#[cfg(debug_assertions)]
fn resolved_location(path: &std::path::Path) -> Result<std::path::PathBuf> {
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(anyhow!(
            "Choose a profile path without parent-directory components."
        ));
    }
    let existing = path
        .ancestors()
        .find(|part| part.exists())
        .ok_or_else(|| anyhow!("Could not resolve the profile directory."))?;
    Ok(std::fs::canonicalize(existing)?.join(path.strip_prefix(existing)?))
}

#[cfg(all(test, debug_assertions))]
#[allow(clippy::expect_used)]
mod tests {
    use super::{isolated_path, require_packaged_release};
    #[cfg(windows)]
    fn create_shared_fixture(profile: &std::path::Path) {
        std::fs::create_dir_all(profile).expect("make the fixture directory");
        let status = std::process::Command::new("icacls.exe")
            .arg(profile)
            .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
            .output()
            .expect("set an explicit read grant on the empty fixture");
        assert!(status.status.success());
        assert!(
            !kw_security::file_acl::verify(profile, kw_security::PathKind::Directory)
                .is_confirmed()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_development_profile_refuses_a_shared_existing_directory() {
        let root = tempfile::tempdir().expect("temporary test directory");
        let profile = root.path().join("stale-profile");
        create_shared_fixture(&profile);
        assert!(isolated_path(&profile, &[&root.path().join("ordinary")]).is_err());
        assert!(std::fs::read_dir(&profile)
            .expect("still an empty fixture")
            .next()
            .is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_profile_refuses_junctions_and_case_aliases_before_creation() {
        let root = tempfile::tempdir().expect("temporary root");
        let target = root.path().join("target");
        let junction = root.path().join("junction");
        std::fs::create_dir(&target).expect("junction destination");
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("create fixture junction")
            .status
            .success());
        let protected = root.path().join("Ordinary");
        let excluded = &[protected.as_path()];
        assert!(isolated_path(&junction.join("data"), excluded).is_err());
        assert!(!target.join("data").exists());
        assert!(isolated_path(&root.path().join("ORDINARY/data"), excluded).is_err());
        assert!(!protected.exists());
        std::fs::remove_dir(junction).expect("release fixture junction");
    }

    // Run the real startup function in separate processes so its environment and
    // once-only storage selection cannot affect parallel tests.
    #[cfg(windows)]
    #[test]
    fn windows_launcher_and_generated_profiles_hold_private_directories() {
        const MODE: &str = "KW_TEST_DEVELOPMENT_PROFILE_MODE";
        if let Ok(mode) = std::env::var(MODE) {
            let selected = super::prepare("com.knegis.knegiswhisper");
            if mode == "shared-browser" {
                assert!(selected.is_err());
                for variable in ["KW_AUTOMATION_PROFILE", "WEBVIEW2_USER_DATA_FOLDER"] {
                    let path = std::env::var_os(variable).expect("selected fixture path");
                    assert!(std::fs::read_dir(path)
                        .expect("empty directory")
                        .next()
                        .is_none());
                }
                return;
            }
            let guard = selected
                .expect("prepare isolated directories")
                .expect("development profile");
            let data = kw_storage::paths::data_dir();
            let browser = std::path::PathBuf::from(
                std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").expect("browser override was set"),
            );
            assert_ne!(data, browser);
            for path in [&data, &browser] {
                assert!(
                    kw_security::file_acl::verify(path, kw_security::PathKind::Directory)
                        .is_confirmed()
                );
                std::fs::write(path.join("fixture.txt"), b"synthetic fixture")
                    .expect("ordinary child write");
                assert!(std::fs::rename(path, path.with_extension("moved")).is_err());
            }
            let parent = data.parent().expect("profile parent");
            assert!(std::fs::rename(parent, parent.with_extension("moved")).is_err());
            if mode == "generated" {
                assert_eq!(browser, data.join("webview"));
                drop(guard);
                assert!(!parent.exists(), "pins must close before temporary cleanup");
            } else {
                assert_eq!(
                    data,
                    std::fs::canonicalize(
                        std::env::var_os("KW_AUTOMATION_PROFILE")
                            .expect("explicit application profile")
                    )
                    .expect("selected directory")
                );
                assert_eq!(
                    browser,
                    std::fs::canonicalize(parent.join("browser profile"))
                        .expect("selected WebView")
                );
                assert!(
                    kw_security::file_acl::verify(parent, kw_security::PathKind::Directory)
                        .is_confirmed()
                );
                drop(guard);
                let again = isolated_path(&data, &[]).expect("reuse an existing private directory");
                drop(again);
                std::fs::rename(parent, parent.with_extension("moved"))
                    .expect("directory pins closed");
            }
            return;
        }
        for mode in ["generated", "explicit", "shared-browser"] {
            let fixture = tempfile::tempdir().expect("temporary root");
            let mut child =
                std::process::Command::new(std::env::current_exe().expect("current test binary"));
            child.args(["--exact", "development_profile::tests::windows_launcher_and_generated_profiles_hold_private_directories"])
                .env(MODE, mode)
                .env("TEMP", fixture.path())
                .env("TMP", fixture.path())
                .env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--remote-debugging-port=9222")
                .env_remove("KW_AUTOMATION_PROFILE")
                .env_remove("WEBVIEW2_USER_DATA_FOLDER");
            if mode != "generated" {
                let selected = fixture.path().join("nested").join("Håkan_Test");
                if mode == "shared-browser" {
                    create_shared_fixture(&selected.join("browser profile"));
                }
                child
                    .env("KW_AUTOMATION_PROFILE", selected.join("database profile"))
                    .env(
                        "WEBVIEW2_USER_DATA_FOLDER",
                        selected.join("browser profile"),
                    );
            }
            let output = child.output().expect("run native profile setup");
            assert!(
                output.status.success(),
                "{mode}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    #[test]
    fn release_profiles_require_bundled_assets_and_no_debugger() {
        assert!(require_packaged_release(false, false).is_ok());
        assert!(require_packaged_release(true, false).is_err());
        assert!(require_packaged_release(false, true).is_err());
        assert!(require_packaged_release(true, true).is_err());
    }
    #[test]
    fn development_profiles_cannot_select_the_production_data_tree() {
        let root = tempfile::tempdir().expect("temporary root");
        let ordinary = root.path().join("regular");
        let excluded = &[ordinary.as_path()];
        assert!(isolated_path(root.path(), excluded).is_err());
        std::fs::create_dir(&ordinary).expect("regular profile");
        assert!(isolated_path(&ordinary, excluded).is_err());
        assert!(isolated_path(root.path(), excluded).is_err());
        assert!(isolated_path(&ordinary.join("nested"), excluded).is_err());
        assert!(!ordinary.join("nested").exists());
        assert!(isolated_path(std::path::Path::new("relative"), excluded).is_err());
        assert!(isolated_path(&root.path().join("fixture"), excluded).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let created = root.path().join("fixture");
            assert_eq!(
                std::fs::metadata(&created)
                    .expect("profile")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            std::fs::set_permissions(&created, std::fs::Permissions::from_mode(0o755))
                .expect("legacy permissions");
            assert!(isolated_path(&created, excluded).is_err());
        }
    }
}
