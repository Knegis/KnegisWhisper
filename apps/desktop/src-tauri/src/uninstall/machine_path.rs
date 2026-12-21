//! Per-machine install paths may be customized only under an ACL that keeps
//! the elevated entry points and their ancestors under administrator control.
use super::windows::{fail, open_pinned, Result};
use std::{
    fs,
    os::windows::io::AsRawHandle,
    path::{Component, Path, Prefix},
};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
    },
};

/// Windows system, built-in administrators, and the TrustedInstaller service.
/// # Safety
/// The supplied SID must be valid for the duration of the call.
unsafe fn trusted(sid: PSID) -> Result<bool> {
    let mut s = PWSTR::null();
    // SAFETY: The caller borrows a SID from the live security descriptor. Copy the returned string before LocalFree.
    unsafe {
        ConvertSidToStringSidW(sid, &mut s)?;
        let text = s.to_string();
        let _ = LocalFree(HLOCAL(s.0.cast()));
        Ok(matches!(
            text?.as_str(),
            "S-1-5-18"
                | "S-1-5-32-544"
                | "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
        ))
    }
}

fn check_acl(path: &Path, protect_contents: bool) -> Result<()> {
    let file = open_pinned(path, false)?;
    // SAFETY: file stays open and the descriptor owns both the owner SID and ACL until LocalFree. Read only entries returned by GetAce and check their type before casting.
    unsafe {
        let mut owner = PSID::default();
        let mut acl = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut acl),
            None,
            Some(&mut sd),
        )
        .ok()?;
        let result = (|| -> Result<()> {
            if owner.is_invalid() || !trusted(owner)? || acl.is_null() {
                return fail(
                    "The installation path must be owned and protected by administrators.",
                );
            }
            // Ancestors that allow creation of siblings (e.g. the volume root)
            // are safe only while the existing protected child cannot be replaced.
            let mut mutations = DELETE.0
                | WRITE_DAC.0
                | WRITE_OWNER.0
                | FILE_DELETE_CHILD.0
                | FILE_WRITE_ATTRIBUTES.0
                | FILE_WRITE_EA.0
                | GENERIC_WRITE.0
                | GENERIC_ALL.0;
            if protect_contents {
                mutations |= FILE_ADD_FILE.0 | FILE_ADD_SUBDIRECTORY.0;
            }
            for i in 0..(*acl).AceCount {
                let mut ace = std::ptr::null_mut();
                GetAce(acl, u32::from(i), &mut ace)?;
                let header = &*ace.cast::<ACE_HEADER>();
                if u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0 {
                    continue;
                }
                match header.AceType {
                    0 => {
                        // ACCESS_ALLOWED_ACE stores a variable-length SID at SidStart.
                        let allow = &*ace.cast::<ACCESS_ALLOWED_ACE>();
                        let sid = PSID(std::ptr::addr_of!(allow.SidStart).cast_mut().cast());
                        if allow.Mask & mutations != 0 && !trusted(sid)? {
                            return fail("The installation path grants write or replacement rights to a non-administrator.");
                        }
                    }
                    1 => {} // ACCESS_DENIED_ACE grants no rights
                    _ => {
                        return fail(
                            "The installation path uses an unsupported access-control entry.",
                        )
                    }
                }
            }
            Ok(())
        })();
        let _ = LocalFree(HLOCAL(sd.0));
        result
    }
}

pub(super) fn verify(dir: &Path, allow_new: bool) -> Result<()> {
    let mut parts = dir.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || !matches!(parts.next(), Some(Component::RootDir))
        || parts.clone().next().is_none()
        || parts.any(|p| !matches!(p, Component::Normal(_)))
    {
        return fail("Choose an absolute installation directory on a local drive.");
    }
    let chain: Vec<_> = dir.ancestors().collect();
    let root = super::windows::wide(chain.last().ok_or("Missing volume root")?);
    // DRIVE_FIXED. Drive-letter syntax alone also accepts network mappings.
    // SAFETY: root is a live NUL-terminated drive root, borrowed only for this call.
    if unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) } != 3 {
        return fail("Per-machine application files require a fixed local volume.");
    }
    for node in chain.into_iter().rev() {
        match fs::symlink_metadata(node) {
            Ok(meta) if meta.is_dir() => check_acl(node, node == dir)?,
            Ok(_) => return fail("The installation path contains a non-directory component."),
            Err(e) if allow_new && e.kind() == std::io::ErrorKind::NotFound => {
                // Create one component at a time and inspect the actual inherited
                // ACL. An inherit-only grant on the parent can become effective here.
                check_acl(node.parent().ok_or("Missing installation parent")?, true)?;
                fs::create_dir(node)?;
                check_acl(node, true)?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("dll"))
        {
            check_acl(&p, true)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_standard_machine_program_files_directory() {
        let dir = super::super::windows::folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles)
            .expect("Windows Program Files");
        verify(&dir, false).expect("protected machine directory");
    }

    #[test]
    fn rejects_user_writable_staging_as_an_installation() {
        let temp = tempfile::tempdir().expect("private fixture");
        assert!(verify(temp.path(), false).is_err());
    }

    #[test]
    fn rejects_relative_paths_shares_and_the_volume_root() {
        for value in [
            r"relative",
            r"C:\",
            r"\\server\share\app",
            r"C:\apps\..\chosen",
        ] {
            assert!(verify(Path::new(value), false).is_err());
        }
    }
}
