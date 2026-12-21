//! Installing the two models a diarization run needs.
//!
//! Pyannote segmentation is discovered as `model.onnx` inside `extract_dir`;
//! ResNet34 LM speaker embedding is a single ONNX file at `file_name`. The registry
//! generator rejects entries declaring both or neither, so discovery and install
//! agree on what must exist. A directory alone never counts as installed.
//!
//! Segmentation now uses an immutable per-file manifest and the shared
//! `kw_transcription_core::sherpa_models::install_verified_files` installer.
//! It bounds and hashes the transfer, stages beside the destination, serializes
//! competing installs with an OS lock, and recovers interrupted staging/backup
//! directories on retry. The old archive layout is preserved for existing users.
//!
//! The English ResNet34 LM embedding uses a fixed-commit Hugging Face mirror, downloaded
//! and hashed on 2026-12-21 to confirm it matches the tested model. Its
//! single-file download writes to a private staging directory, checks the exact
//! pinned size and digest, and renames only verified bytes into place. Archive
//! fallback entries also use `kw_sidecar::extract_with_limit` to enforce a
//! separate decompression ceiling. Missing pins refuse installation; display
//! size estimates do not replace integrity checks.
//!
//! These staging rules matter because [`installed`] discovers models by path:
//! a half-written ONNX file at its final location could otherwise appear ready.
//! Downloads go through `NetworkPolicy` as user-triggered model requests.
//!
//! Only the English ResNet34 LM embedding is offered for new installations.
//! The original CAM++ model remains usable for anonymous labels.

use std::path::{Path, PathBuf};

use kw_network_policy::{NetworkPolicy, RequestPurpose};
use kw_provider_registry::{DiarizationModel, DiarizationRole};

/// Why installing a diarization model failed.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error(transparent)]
    Files(#[from] kw_transcription_core::sherpa_models::SherpaModelError),
    #[error(transparent)]
    Network(#[from] kw_network_policy::PolicyError),

    #[error(transparent)]
    Extract(#[from] kw_sidecar::InstallError),

    #[error(transparent)]
    Integrity(#[from] kw_sidecar::IntegrityError),

    #[error("{model} has no pinned {field}; refusing an unauthenticated install")]
    MissingPin { model: String, field: &'static str },

    #[error(
        "{model} declares neither an archive directory nor a file name, so there is no way to \
         know what installing it should produce"
    )]
    Shapeless { model: String },

    #[error("{model} downloaded and extracted, but not into the expected layout: {source}")]
    Layout {
        model: String,
        #[source]
        source: crate::diarization::LayoutError,
    },

    #[error("could not {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Progress of one model's install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Downloading { written: u64, total: Option<u64> },
    Verifying,
    Extracting,
}

/// Where one model ends up under the diarization models root.
///
/// One function for both shapes, because every caller that wants a path wants
/// it without first asking which kind of model this is.
#[must_use]
pub fn model_path(root: &Path, model: &DiarizationModel) -> Option<PathBuf> {
    model
        .extract_dir
        .as_ref()
        .or(model.file_name.as_ref())
        .map(|name| root.join(name))
}

/// The two paths [`crate::diarization::Models::locate`] wants, if both models
/// are installed.
///
/// Returns `None` rather than an error when something is missing: "not
/// installed yet" is the ordinary state of a machine that has never used this
/// feature, and an error would make the status call look like a fault.
#[must_use]
pub fn installed(root: &Path, models: &[DiarizationModel]) -> Option<crate::diarization::Models> {
    let seg = of_role(models, DiarizationRole::Segmentation)?;
    let emb = of_role(models, DiarizationRole::Embedding)?;
    crate::diarization::Models::locate(&model_path(root, seg)?, &model_path(root, emb)?).ok()
}

/// Keep existing installations usable for anonymous labels until the user
/// downloads the new embedding. Known voices must use only the current pin.
pub fn installed_for_labels(
    root: &Path,
    models: &[DiarizationModel],
) -> Option<crate::diarization::Models> {
    installed(root, models).or_else(|| {
        let seg = of_role(models, DiarizationRole::Segmentation)?;
        let legacy = root.join("3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx");
        crate::diarization::Models::locate(&model_path(root, seg)?, &legacy).ok()
    })
}

/// Whether one model on its own is installed.
///
/// Per model rather than per pair, because a screen offering two downloads has
/// to be able to say which of them is already there.
#[must_use]
pub fn is_installed(root: &Path, model: &DiarizationModel) -> bool {
    match model_path(root, model) {
        // The archive's own `model.onnx` rather than the directory: a partial
        // extraction leaves a directory behind, and that must not read as
        // installed. The same rule `sherpa_models::is_installed` follows.
        Some(path) if model.extract_dir.is_some() => path
            .join(crate::diarization::SEGMENTATION_MODEL_FILE)
            .is_file(),
        Some(path) => path.is_file(),
        None => false,
    }
}

fn of_role(models: &[DiarizationModel], role: DiarizationRole) -> Option<&DiarizationModel> {
    models.iter().find(|m| m.role == Some(role))
}

/// Download one model, verify it, and put it where [`installed`] will find it.
///
/// # Errors
///
/// [`InstallError`], which distinguishes a refused install (no pin) from a
/// failed one.
pub async fn install(
    policy: &NetworkPolicy,
    model: &DiarizationModel,
    root: &Path,
    // Held across awaits, so `Send`; see `NetworkPolicy::download_to_file`.
    progress: &mut (dyn FnMut(Progress) + Send),
) -> Result<PathBuf, InstallError> {
    std::fs::create_dir_all(root).map_err(|source| InstallError::Io {
        action: "create",
        path: root.to_path_buf(),
        source,
    })?;

    let destination = model_path(root, model).ok_or_else(|| InstallError::Shapeless {
        model: model.id.clone(),
    })?;

    if !model.files.is_empty() {
        let folder = model
            .extract_dir
            .as_deref()
            .ok_or_else(|| InstallError::Shapeless {
                model: model.id.clone(),
            })?;
        kw_transcription_core::sherpa_models::install_verified_files(
            policy,
            &model.id,
            &model.files,
            root,
            folder,
            &[crate::diarization::SEGMENTATION_MODEL_FILE],
            &mut |p| match p {
                kw_transcription_core::sherpa_models::Progress::Downloading { written, total } => {
                    progress(Progress::Downloading { written, total })
                }
                kw_transcription_core::sherpa_models::Progress::Extracting => {
                    progress(Progress::Extracting)
                }
            },
        )
        .await?;
        return Ok(destination);
    }

    let expected_size = model
        .expected_size_bytes
        .ok_or_else(|| InstallError::MissingPin {
            model: model.id.clone(),
            field: "compressed size",
        })?;
    let digest = model
        .sha256
        .as_deref()
        .ok_or_else(|| InstallError::MissingPin {
            model: model.id.clone(),
            field: "SHA-256 digest",
        })?;
    let digest = kw_sidecar::Sha256Digest::parse(digest).map_err(|_| InstallError::MissingPin {
        model: model.id.clone(),
        field: "valid SHA-256 digest",
    })?;

    let staging =
        kw_security::private_directory::model_staging(root).map_err(|source| InstallError::Io {
            action: "create model staging directory",
            path: root.to_owned(),
            source,
        })?;
    let partial = staging.path().join("model");

    policy
        .download_to_file_bounded(
            RequestPurpose::UserTriggeredModelDownload,
            &model.download_url,
            &partial,
            expected_size,
            &mut |written, total| progress(Progress::Downloading { written, total }),
        )
        .await?;

    progress(Progress::Verifying);
    kw_sidecar::integrity::verify(&partial, expected_size, &digest)?;

    if model.extract_dir.is_some() {
        let limit = model
            .max_extracted_size_bytes
            .ok_or_else(|| InstallError::MissingPin {
                model: model.id.clone(),
                field: "extracted-size limit",
            })?;
        progress(Progress::Extracting);

        // A previous incomplete extraction must not merge with this one.
        let _ = std::fs::remove_dir_all(&destination);

        // Empty payload directory, as `sherpa_models::install` does: the
        // archive's whole internal structure is what discovery was measured
        // against, so nothing is stripped.
        kw_sidecar::extract_with_limit(
            &partial,
            kw_sidecar::ArchiveKind::TarBz2,
            "",
            "",
            root,
            limit,
        )?;
        let _ = std::fs::remove_file(&partial);

        let model_file = destination.join(crate::diarization::SEGMENTATION_MODEL_FILE);
        if !model_file.is_file() {
            return Err(InstallError::Layout {
                model: model.id.clone(),
                source: crate::diarization::LayoutError::MissingSegmentation {
                    dir: destination.clone(),
                    file: crate::diarization::SEGMENTATION_MODEL_FILE,
                },
            });
        }
    } else {
        std::fs::rename(&partial, &destination).map_err(|source| InstallError::Io {
            action: "move into place",
            path: destination.clone(),
            source,
        })?;
    }

    Ok(destination)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    fn model_fixture() -> tempfile::TempDir {
        let mut directory = tempfile::Builder::new();
        directory.prefix("kw-diar-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            directory.permissions(std::fs::Permissions::from_mode(0o700));
        }
        directory.tempdir().expect("private model fixture")
    }
    use super::*;

    fn shipped() -> &'static [DiarizationModel] {
        &kw_provider_registry::registry()
            .expect("the shipped registry loads")
            .local_asr
            .diarization
    }

    #[tokio::test]
    #[ignore = "Downloads the pinned 6 MB segmentation model"]
    async fn pinned_segmentation_installs_from_immutable_files() {
        let dir = tempfile::tempdir().unwrap();
        let model = model(DiarizationRole::Segmentation);
        assert!(!model.files.is_empty());
        let policy = NetworkPolicy::new().unwrap();
        let path = install(&policy, model, dir.path(), &mut |p| {
            assert!(!matches!(p, Progress::Extracting));
        })
        .await
        .unwrap();
        assert!(path
            .join(crate::diarization::SEGMENTATION_MODEL_FILE)
            .is_file());
        assert!(is_installed(dir.path(), model));
    }

    fn model(role: DiarizationRole) -> &'static DiarizationModel {
        of_role(shipped(), role).expect("both roles are in the shipped registry")
    }

    #[tokio::test]
    #[ignore = "Downloads the pinned 26 MB ResNet34 LM embedding"]
    async fn pinned_resnet_installs_from_immutable_file() {
        let dir = model_fixture();
        let model = model(DiarizationRole::Embedding);
        let policy = NetworkPolicy::new().unwrap();
        let path = install(&policy, model, dir.path(), &mut |p| {
            assert!(!matches!(p, Progress::Extracting));
        })
        .await
        .unwrap();
        assert_eq!(
            path,
            dir.path().join("wespeaker_en_voxceleb_resnet34_LM.onnx")
        );
        assert!(is_installed(dir.path(), model));
    }

    #[test]
    fn legacy_labels_survive_upgrade_but_voice_matching_requires_resnet() {
        let fixture = model_fixture();
        let root = fixture.path();
        let seg = model_path(root, model(DiarizationRole::Segmentation)).unwrap();
        std::fs::create_dir_all(&seg).unwrap();
        std::fs::write(seg.join("model.onnx"), b"fixture").unwrap();
        let legacy = root.join("3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx");
        std::fs::write(&legacy, b"legacy").unwrap();
        assert_eq!(
            installed_for_labels(root, shipped()).unwrap().embedding,
            legacy
        );
        assert!(installed(root, shipped()).is_none());
        let current = root.join("wespeaker_en_voxceleb_resnet34_LM.onnx");
        std::fs::write(&current, b"current").unwrap();
        assert_eq!(
            installed_for_labels(root, shipped()).unwrap().embedding,
            current
        );
        assert_eq!(installed(root, shipped()).unwrap().embedding, current);
        assert!(legacy.exists());
    }

    #[test]
    fn the_two_shapes_produce_two_different_paths() {
        let root = Path::new("/models/diar");
        let seg = model_path(root, model(DiarizationRole::Segmentation)).unwrap();
        let emb = model_path(root, model(DiarizationRole::Embedding)).unwrap();

        // A directory to extract into, against a file to land as.
        assert!(seg.ends_with("sherpa-onnx-pyannote-segmentation-3-0"));
        assert!(emb.extension().is_some_and(|e| e == "onnx"));
        assert_ne!(seg, emb);
    }

    #[test]
    fn a_model_declaring_neither_shape_has_no_path() {
        // The generator refuses to emit one, so this can only arrive from a
        // hand-edited registry -- and `install` answers it with `Shapeless`
        // rather than picking a path.
        let mut broken = model(DiarizationRole::Embedding).clone();
        broken.file_name = None;
        broken.extract_dir = None;
        assert_eq!(model_path(Path::new("/m"), &broken), None);
    }

    #[test]
    fn an_extracted_directory_with_no_model_file_is_not_installed() {
        // The failure this rule exists for: an interrupted extraction leaves
        // the directory behind. Without the file check, the next launch reads
        // that as an installed model and the CLI fails much later with a
        // sentence about configuration.
        let fixture = model_fixture();
        let root = fixture.path();
        let seg = model(DiarizationRole::Segmentation);

        std::fs::create_dir_all(model_path(root, seg).unwrap()).unwrap();
        assert!(
            !is_installed(root, seg),
            "an empty directory is not a model"
        );

        std::fs::write(
            model_path(root, seg)
                .unwrap()
                .join(crate::diarization::SEGMENTATION_MODEL_FILE),
            b"not really a model",
        )
        .unwrap();
        assert!(is_installed(root, seg));
    }

    #[test]
    fn both_must_be_there_before_a_run_can_be_configured() {
        // `installed` is what decides whether the feature can be offered at
        // all. One model of two is not half a diarization -- it is none.
        let fixture = model_fixture();
        let root = fixture.path();
        let seg = model(DiarizationRole::Segmentation);
        let emb = model(DiarizationRole::Embedding);

        assert!(installed(root, shipped()).is_none(), "nothing installed");

        std::fs::create_dir_all(model_path(root, seg).unwrap()).unwrap();
        std::fs::write(
            model_path(root, seg)
                .unwrap()
                .join(crate::diarization::SEGMENTATION_MODEL_FILE),
            b"x",
        )
        .unwrap();
        assert!(
            installed(root, shipped()).is_none(),
            "the segmentation model alone cannot diarize"
        );

        std::fs::write(model_path(root, emb).unwrap(), b"x").unwrap();
        let pair = installed(root, shipped()).expect("both installed");
        assert!(pair
            .segmentation
            .ends_with(crate::diarization::SEGMENTATION_MODEL_FILE));
    }

    #[tokio::test]
    async fn an_unpinned_model_is_refused_before_any_request() {
        // The same refusal `sherpa_models::install` makes. Asserted against a
        // model with the digest stripped rather than against the shipped pair,
        // which are both pinned -- so this stays a test of the refusal and not
        // of today's registry contents.
        let mut unpinned = model(DiarizationRole::Embedding).clone();
        unpinned.sha256 = None;
        let policy = kw_network_policy::NetworkPolicy::new().expect("a policy");
        let fixture = model_fixture();
        let root = fixture.path();

        let err = install(&policy, &unpinned, root, &mut |_| {})
            .await
            .expect_err("an unpinned model must not be downloaded");
        assert!(
            matches!(err, InstallError::MissingPin { field, .. } if field.contains("digest")),
            "{err}"
        );
    }
}
