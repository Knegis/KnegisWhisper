//! Darwin evaluates extended ACL entries before the BSD mode. Inspect the
//! held inode and preserve deny entries, including inherited system policies.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{self, NonNull};

// Darwin <sys/acl.h>. Directory ancestors may grant list, search, read
// attributes, read extended attributes, read security, or synchronize.
const ACL_TYPE_EXTENDED: c_int = 0x100;
const ACL_EXTENDED_ALLOW: c_int = 1;
const ACL_EXTENDED_DENY: c_int = 2;
const ACL_ENTRY_FILE_INHERIT: c_int = 1 << 5;
const ANCESTOR_READ_RIGHTS: u64 = (1 << 1) | (1 << 3) | (1 << 7) | (1 << 9) | (1 << 11) | (1 << 20);

unsafe extern "C" {
    fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
    fn acl_get_link_np(path: *const c_char, kind: c_int) -> *mut c_void;
    fn acl_set_fd_np(fd: c_int, acl: *mut c_void, kind: c_int) -> c_int;
    fn acl_set_link_np(path: *const c_char, kind: c_int, acl: *mut c_void) -> c_int;
    fn acl_get_entry(acl: *mut c_void, index: c_int, entry: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
    fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> c_int;
    fn acl_get_flagset_np(entry: *mut c_void, flags: *mut *mut c_void) -> c_int;
    fn acl_get_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
    fn acl_delete_entry(acl: *mut c_void, entry: *mut c_void) -> c_int;
    fn acl_free(acl: *mut c_void) -> c_int;
}

struct Acl(NonNull<c_void>);

impl Drop for Acl {
    fn drop(&mut self) {
        // SAFETY: Darwin allocated the ACL and transferred ownership to us.
        unsafe { acl_free(self.0.as_ptr()) };
    }
}

enum Target<'a> {
    Handle(&'a File),
    // SQLite already owns POSIX record locks on this inode. The caller
    // checked the parent chain and the single-link, owned, regular leaf.
    InVerifiedDirectory(&'a CStr),
}

#[derive(Clone, Copy)]
enum Scope {
    Private,
    Ancestor,
    FileParent,
}

impl Scope {
    fn permits(self, entry: *mut c_void, mask: u64) -> io::Result<bool> {
        if mask == 0 {
            return Ok(true);
        }
        match self {
            Self::Private => Ok(false),
            Self::Ancestor => Ok(mask & !ANCESTOR_READ_RIGHTS == 0),
            Self::FileParent if mask & !ANCESTOR_READ_RIGHTS != 0 => Ok(false),
            Self::FileParent => {
                let mut flags = ptr::null_mut();
                // SAFETY: the iterator's current entry and its flag set are live.
                status(unsafe { acl_get_flagset_np(entry, &mut flags) })?;
                // SAFETY: the previous call returned flags borrowed from this live ACL entry.
                match unsafe { acl_get_flag_np(flags, ACL_ENTRY_FILE_INHERIT) } {
                    0 => Ok(true),
                    1 => Ok(false),
                    _ => Err(io::Error::last_os_error()),
                }
            }
        }
    }
}

fn status(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

impl Target<'_> {
    fn read(&self) -> io::Result<Option<Acl>> {
        // SAFETY: the borrowed file or NUL-terminated pathname is live.
        let raw = unsafe {
            match self {
                Self::Handle(file) => acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED),
                Self::InVerifiedDirectory(path) => {
                    acl_get_link_np(path.as_ptr(), ACL_TYPE_EXTENDED)
                }
            }
        };
        if let Some(acl) = NonNull::new(raw) {
            return Ok(Some(Acl(acl)));
        }
        let error = io::Error::last_os_error();
        // Darwin's filesec_get_property(FILESEC_ACL) reports ENOENT when
        // the inode has no extended ACL. All other lookup errors are fatal.
        if error.raw_os_error() == Some(libc::ENOENT) {
            Ok(None)
        } else {
            Err(error)
        }
    }

    fn apply(&self, acl: &Acl) -> io::Result<()> {
        // SAFETY: all pointers and descriptors live through this call.
        status(unsafe {
            match self {
                Self::Handle(file) => {
                    acl_set_fd_np(file.as_raw_fd(), acl.0.as_ptr(), ACL_TYPE_EXTENDED)
                }
                Self::InVerifiedDirectory(path) => {
                    acl_set_link_np(path.as_ptr(), ACL_TYPE_EXTENDED, acl.0.as_ptr())
                }
            }
        })
    }

    fn inspect(&self, scope: Scope, repair: bool) -> io::Result<()> {
        let Some(acl) = self.read()? else {
            return Ok(());
        };
        let mut index = 0; // ACL_FIRST_ENTRY
        let mut changed = false;
        loop {
            let mut entry = ptr::null_mut();
            // SAFETY: acl is live, and entry receives a borrowed pointer.
            if unsafe { acl_get_entry(acl.0.as_ptr(), index, &mut entry) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EINVAL) {
                    // Darwin returns EINVAL when the iterator is exhausted.
                    break;
                }
                return Err(error);
            }
            index = -1; // ACL_NEXT_ENTRY
            let mut tag = 0;
            // SAFETY: this entry belongs to the ACL being iterated.
            status(unsafe { acl_get_tag_type(entry, &mut tag) })?;
            match tag {
                ACL_EXTENDED_DENY => continue,
                ACL_EXTENDED_ALLOW => {}
                _ => return Err(io::Error::other("unrecognized macOS ACL entry")),
            }
            let mut mask = 0;
            // SAFETY: the entry is still live and mask is a writable u64.
            status(unsafe { acl_get_permset_mask_np(entry, &mut mask) })?;
            if scope.permits(entry, mask)? {
                continue;
            }
            if !repair {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "macOS ACL grants additional access",
                ));
            }
            // SAFETY: Darwin adjusts the iterator when deleting its current entry.
            status(unsafe { acl_delete_entry(acl.0.as_ptr(), entry) })?;
            changed = true;
        }
        if changed {
            self.apply(&acl)?;
            self.inspect(scope, false)?;
        }
        Ok(())
    }
}

pub(crate) fn check_ancestor(file: &File) -> io::Result<()> {
    Target::Handle(file).inspect(Scope::Ancestor, false)
}

pub(crate) fn check_file_parent(file: &File) -> io::Result<()> {
    Target::Handle(file).inspect(Scope::FileParent, false)
}

pub(crate) fn private(file: &File, repair: bool) -> io::Result<()> {
    Target::Handle(file).inspect(Scope::Private, repair)
}

pub(crate) fn repair_without_opening(path: &Path) -> io::Result<()> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    Target::InVerifiedDirectory(&name).inspect(Scope::Private, true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{file_acl, private_content, private_directory, PathKind};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::process::Command;

    fn chmod(path: &Path, args: &[&str]) {
        let output = Command::new("/bin/chmod")
            .args(args)
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn acl_list(path: &Path) -> String {
        let output = Command::new("/bin/ls")
            .arg("-lde")
            .arg(path)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn named_grants_on_a_mode_0600_inode_are_verified_and_repaired_by_handle() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture");
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        chmod(&path, &["+a", "everyone deny delete"]);
        chmod(&path, &["+a", "everyone allow read"]);
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(!file_acl::verify_open_file(&file).is_confirmed());
        assert!(!file_acl::verify(&path, PathKind::File).is_confirmed());
        private_content::secure_open_file(&file).unwrap();
        let acl = acl_list(&path);
        assert!(acl.contains("deny delete") && !acl.contains("allow"));
        assert!(file_acl::verify_open_file(&file).is_confirmed());
        chmod(&path, &["-N"]);
    }

    #[test]
    fn private_children_remove_inherited_read_grants_and_leave_the_selected_parent_alone() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path();
        chmod(
            parent,
            &[
                "+a",
                "everyone allow list,search,file_inherit,directory_inherit",
            ],
        );
        let before = acl_list(parent);
        let profile = parent.join("profile");
        private_directory::prepare_profile(&profile, false).unwrap();
        assert!(file_acl::verify(&profile, PathKind::Directory).is_confirmed());
        let stage = private_directory::PrivateDirectory::create(parent, "scratch").unwrap();
        let data = stage.path().join("fixture");
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&data)
            .unwrap();
        assert!(file_acl::verify_open_file(&file).is_confirmed());
        assert!(private_content::prepare_sqlite(&parent.join("database")).is_err());
        assert!(!parent.join("database").exists());
        assert_eq!(acl_list(parent).lines().nth(1), before.lines().nth(1));
        chmod(&profile, &["+a", "everyone allow list"]);
        assert!(private_directory::prepare_profile(&profile, false).is_err());
        private_directory::prepare_profile(&profile, true).unwrap();
        assert!(file_acl::verify(&profile, PathKind::Directory).is_confirmed());
        chmod(parent, &["-N"]);
        chmod(parent, &["+a", "everyone allow list"]);
        private_content::prepare_sqlite(&parent.join("database")).unwrap();
        assert!(file_acl::verify(&parent.join("database"), PathKind::File).is_confirmed());
    }

    #[test]
    fn mutable_ancestor_acl_rejects_creation_without_changing_that_directory() {
        let temp = tempfile::tempdir().unwrap();
        chmod(temp.path(), &["+a", "everyone allow add_file"]);
        assert!(private_directory::PrivateDirectory::create(temp.path(), "scratch").is_err());
        assert!(!temp.path().join("scratch").exists());
        assert!(private_directory::prepare_profile(temp.path(), true).is_err());
        assert!(acl_list(temp.path()).contains("allow add_file"));
    }
}
