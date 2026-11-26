//! Verify the Authenticode signer on the locked image used for WebView2 setup.
use super::windows::{fail, folder, open_pinned, wide, Result};
use std::{
    fs::File,
    mem::size_of,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::HANDLE,
        Security::{Cryptography::*, WinTrust::*},
        UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86},
    },
};

const BOOTSTRAPPER: &str = "MicrosoftEdgeWebview2Setup.exe";
const INSTALLER: &str = "MicrosoftEdgeWebView2RuntimeInstaller.exe";
const UPDATE_APP: &str = "appguid={F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}&needsadmin=true";

enum Operation {
    Install { image: &'static str, silent: bool },
    Update,
}

fn operation(args: &[String]) -> Result<Operation> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["--install-webview2", kind] | ["--install-webview2", kind, "/silent"] => {
            let image = match *kind {
                "bootstrapper" => BOOTSTRAPPER,
                "offline" => INSTALLER,
                _ => return fail("Unsupported WebView2 installer"),
            };
            Ok(Operation::Install {
                image,
                silent: args.len() == 3,
            })
        }
        ["--update-webview2"] => Ok(Operation::Update),
        _ => fail("Unsupported WebView2 installer arguments"),
    }
}

fn machine_updater() -> Result<PathBuf> {
    for id in [FOLDERID_ProgramFilesX86, FOLDERID_ProgramFiles] {
        if let Ok(root) = folder(&id) {
            let path = root.join(r"Microsoft\EdgeUpdate\MicrosoftEdgeUpdate.exe");
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    fail("The machine Microsoft Edge updater was not found")
}

pub(super) fn run(args: &[String]) -> Result<i32> {
    let operation = operation(args)?;
    let helper = std::env::current_exe()?;
    let stage = helper
        .parent()
        .ok_or("Missing installer staging directory")?;
    let program_files = folder(&FOLDERID_ProgramFiles)?.canonicalize()?;
    if stage.canonicalize()?.parent() != Some(&program_files)
        || !stage
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dir"))
    {
        return fail("WebView2 setup requires the protected installer staging directory");
    }
    super::machine_path::verify(stage, false)?;
    let (image, params): (PathBuf, &[&str]) = match operation {
        Operation::Install {
            image,
            silent: true,
        } => (stage.join(image), &["/silent", "/install"]),
        Operation::Install {
            image,
            silent: false,
        } => (stage.join(image), &["/install"]),
        Operation::Update => {
            let updater = machine_updater()?;
            super::machine_path::verify(
                updater.parent().ok_or("Missing updater directory")?,
                false,
            )?;
            (updater, &["/install", UPDATE_APP])
        }
    };
    let mut child = with_verified_image(&image, |image| {
        Ok(Command::new(image)
            .args(params)
            .current_dir(stage)
            .spawn()?)
    })?;
    Ok(child.wait()?.code().unwrap_or(1))
}

/// Keep every path component and the verified ordinary file open without write
/// or delete sharing until Windows has created the process and mapped its image.
fn with_verified_image<T>(path: &Path, launch: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let mut components: Vec<_> = path.ancestors().collect();
    components.reverse();
    let pins = components
        .into_iter()
        .map(|p| open_pinned(p, false))
        .collect::<Result<Vec<_>>>()?;
    let file = pins.last().ok_or("Missing WebView2 setup image")?;
    if !file.metadata()?.is_file() {
        return fail("Expected a regular WebView2 image");
    }
    verify_signer(path, file)?;
    let result = launch(path);
    drop(pins);
    result
}

fn verify_signer(path: &Path, file: &File) -> Result<()> {
    let path = wide(path);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: Windows borrows the path, image handle and typed request for this call.
    let status = unsafe { WinVerifyTrustEx(None, &mut action, &mut trust) };
    let result = if status == 0 {
        verified_microsoft_publisher(trust.hWVTStateData)
    } else {
        fail(format!(
            "WebView2 Authenticode verification failed ({status:#010x})"
        ))
    };
    trust.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: Release exactly the provider state created by VERIFY, including on failure.
    unsafe { WinVerifyTrustEx(None, &mut action, &mut trust) };
    result
}

fn verified_microsoft_publisher(state: HANDLE) -> Result<()> {
    // SAFETY: the caller keeps the successful WinTrust verification state alive until return.
    unsafe {
        let data = WTHelperProvDataFromStateData(state);
        if data.is_null() {
            return fail("Missing Authenticode provider data");
        }
        let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0);
        let signer = signer
            .as_mut()
            .ok_or("Missing Authenticode primary signer")?;
        if signer.dwError != 0 || signer.pChainContext.is_null() {
            return fail("Unverified Authenticode primary signer");
        }
        let policy = CERT_CHAIN_POLICY_PARA {
            cbSize: size_of::<CERT_CHAIN_POLICY_PARA>() as u32,
            // WebView2 uses Microsoft's application signing hierarchy.
            dwFlags: CERT_CHAIN_POLICY_FLAGS(
                MICROSOFT_ROOT_CERT_CHAIN_POLICY_CHECK_APPLICATION_ROOT_FLAG
                    | MICROSOFT_ROOT_CERT_CHAIN_POLICY_DISABLE_FLIGHT_ROOT_FLAG,
            ),
            ..Default::default()
        };
        let mut status = CERT_CHAIN_POLICY_STATUS {
            cbSize: size_of::<CERT_CHAIN_POLICY_STATUS>() as u32,
            ..Default::default()
        };
        let valid = CertVerifyCertificateChainPolicy(
            CERT_CHAIN_POLICY_MICROSOFT_ROOT,
            signer.pChainContext,
            &policy,
            &mut status,
        );
        if !valid.as_bool() || status.dwError != 0 {
            return fail("WebView2 setup must chain to a production Microsoft root");
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0)
            .as_ref()
            .ok_or("Missing Authenticode publisher certificate")?;
        if cert.pCert.is_null() {
            return fail("Missing Authenticode publisher identity");
        }
        let mut name = [0u16; 64];
        let count = CertGetNameStringW(
            cert.pCert,
            CERT_NAME_ATTR_TYPE,
            0,
            Some(szOID_ORGANIZATION_NAME.as_ptr().cast()),
            Some(&mut name),
        );
        if name.get(..count as usize) != Some(wide("Microsoft Corporation").as_slice()) {
            return fail("WebView2 setup requires the Microsoft Corporation publisher");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Read as _, Seek as _, SeekFrom, Write as _},
    };

    #[test]
    fn only_fixed_installer_names_and_arguments_are_accepted() {
        let parse = |input: &str| {
            operation(
                &input
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        for valid in [
            "--install-webview2 bootstrapper",
            "--install-webview2 offline /silent",
            "--update-webview2",
        ] {
            assert!(parse(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "--install-webview2 ../fixture.exe",
            "--install-webview2 offline /other",
            "--update-webview2 arbitrary.exe",
            "--install-webview2 offline /silent extra",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_verified_microsoft_image_and_its_directory_remain_pinned_through_launch() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let stage = temporary.path().join("stage");
        fs::create_dir(&stage)?;
        let image = stage.join(BOOTSTRAPPER);
        // A real, embedded Microsoft signature from the installed machine updater.
        // Copy to the fixture so attempted renames never target installed assets.
        let fixture = machine_updater().or_else(|_| -> Result<PathBuf> {
            Ok(folder(&FOLDERID_ProgramFiles)?.join(r"dotnet\dotnet.exe"))
        })?;
        fs::copy(fixture, &image)?;
        with_verified_image(&image, |path| {
            assert!(fs::OpenOptions::new().write(true).open(path).is_err());
            assert!(fs::rename(path, stage.join("moved")).is_err());
            assert!(fs::rename(&stage, temporary.path().join("moved")).is_err());
            Ok(())
        })?;
        // Alter a byte of the DOS stub. The signed PE's version information remains intact.
        let mut changed = fs::OpenOptions::new().read(true).write(true).open(&image)?;
        let mut byte = [0];
        changed.seek(SeekFrom::Start(64))?;
        changed.read_exact(&mut byte)?;
        byte[0] ^= 1;
        changed.seek(SeekFrom::Start(64))?;
        changed.write_all(&byte)?;
        drop(changed);
        let mut reached = false;
        assert!(with_verified_image(&image, |_| {
            reached = true;
            Ok(())
        })
        .is_err());
        assert!(!reached);
        Ok(())
    }

    #[test]
    fn an_unsigned_image_is_rejected_before_the_launch_callback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let image = temp.path().join(BOOTSTRAPPER);
        fs::copy(std::env::current_exe()?, &image)?;
        let mut reached = false;
        assert!(with_verified_image(&image, |_| {
            reached = true;
            Ok(())
        })
        .is_err());
        assert!(!reached);
        Ok(())
    }

    #[test]
    #[ignore = "requires a Microsoft WebView2 release image; performs verification only"]
    fn verifies_the_supplied_webview2_release_without_launching_it() -> Result<()> {
        let path = PathBuf::from(
            std::env::var_os("KW_WEBVIEW2_SIGNED_FIXTURE").ok_or("Missing release fixture")?,
        );
        with_verified_image(&path, |_| Ok(()))
    }

    #[test]
    #[ignore = "requires an installed Microsoft .NET host"]
    fn creates_a_benign_signed_process_while_the_image_and_ancestors_are_pinned() -> Result<()> {
        let path = folder(&FOLDERID_ProgramFiles)?.join(r"dotnet\dotnet.exe");
        let output = with_verified_image(&path, |image| {
            Ok(Command::new(image).arg("--list-runtimes").output()?)
        })?;
        assert!(output.status.success());
        Ok(())
    }

    #[test]
    #[ignore = "requires a trusted Authenticode release from another publisher"]
    fn rejects_a_trusted_third_party_publisher_without_launching_it() -> Result<()> {
        let path = PathBuf::from(
            std::env::var_os("KW_OTHER_SIGNED_FIXTURE").ok_or("Missing third-party fixture")?,
        );
        let mut reached = false;
        let result = with_verified_image(&path, |_| {
            reached = true;
            Ok(())
        });
        assert!(!reached);
        assert!(matches!(result, Err(ref reason) if reason.to_string().contains("Microsoft")));
        Ok(())
    }
}
