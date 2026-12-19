//! Locate and install the approved conversion tools and report their status.

use super::*;

impl MediaImportRuntime {
    pub(super) fn search_path(&self) -> SearchPath {
        SearchPath {
            bundled: None,
            downloaded: self.sidecar_root.clone(),
        }
    }

    pub(super) fn is_installed(&self, sidecar: MediaSidecar) -> bool {
        let name = sidecar.catalog_name();
        self.catalog.resolve(name).ok().is_some_and(|(_, asset)| {
            kw_sidecar::locate(name, asset, &self.search_path(), &RealFs).is_installed()
        })
    }

    /// What can be said about one sidecar without a download.
    #[must_use]
    pub fn sidecar_status(&self, sidecar: MediaSidecar) -> SidecarStatus {
        SidecarStatus {
            sidecar,
            availability: crate::local_model::Availability::of(
                &self.catalog,
                sidecar.catalog_name(),
            ),
            installed: self.is_installed(sidecar),
        }
    }

    /// Find the installed executable, or explain honestly why there is none:
    /// not published for this platform, or published but not downloaded.
    pub(super) fn locate_executable(
        &self,
        sidecar: MediaSidecar,
    ) -> Result<PathBuf, MediaImportError> {
        let name = sidecar.catalog_name();
        let (_, asset) = self
            .catalog
            .resolve(name)
            .map_err(|err| describe_unavailable(sidecar, err))?;

        let installation = kw_sidecar::locate(name, asset, &self.search_path(), &RealFs);
        installation
            .executable()
            .map(Path::to_path_buf)
            .ok_or_else(|| MediaImportError::SidecarNotInstalled {
                explain: installation.explain(name),
            })
    }

    /// Download, verify and unpack a media-import sidecar, reporting progress
    /// on [`PROGRESS_EVENT`].
    pub async fn install_sidecar<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        sidecar: MediaSidecar,
    ) -> Result<(), MediaImportError> {
        let name = sidecar.catalog_name();
        let (spec, asset) = self
            .catalog
            .resolve(name)
            .map_err(|err| describe_unavailable(sidecar, err))?;

        let root = kw_storage::paths::sidecar_dir().path;

        kw_sidecar::install(&self.policy, spec, asset, &root, &mut |progress| {
            emit_progress(
                app,
                match progress {
                    kw_sidecar::Progress::Downloading { written, total } => {
                        MediaImportProgress::Downloading {
                            sidecar: name.to_owned(),
                            written,
                            total,
                        }
                    }
                    kw_sidecar::Progress::Verifying => MediaImportProgress::Verifying,
                    kw_sidecar::Progress::Extracting => MediaImportProgress::Extracting,
                },
            );
        })
        .await
        .map_err(|err| MediaImportError::SidecarInstall {
            sidecar: name,
            detail: err.to_string(),
        })?;

        emit_progress(app, MediaImportProgress::Done);
        Ok(())
    }
}
