//! Check the actual owner and DACL rather than inferring security from a path.

use std::{
    ffi::c_void,
    fs::{self, Metadata},
    io,
    mem::size_of_val,
    os::windows::fs::MetadataExt,
    path::Path,
    ptr::{self, null_mut},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, INHERIT_ONLY_ACE,
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    Storage::FileSystem::{
        DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_READ_DATA,
        FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use super::invalid;
use std::os::windows::ffi::OsStrExt;

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: this is the owned handle returned by OpenProcessToken.
        unsafe { CloseHandle(self.0) };
    }
}

struct Descriptor(*mut c_void);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: GetNamedSecurityInfoW allocated the descriptor with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn reject_reparse_point(metadata: &Metadata) -> io::Result<()> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid("cache path contains a reparse point"));
    }
    Ok(())
}

pub(super) fn verify_parent_chain(path: &Path) -> io::Result<()> {
    with_user_sid(|sid| {
        for ancestor in path.ancestors().filter(|p| p.has_root()) {
            let metadata = fs::symlink_metadata(ancestor)?;
            reject_reparse_point(&metadata)?;
            if !metadata.is_dir() {
                return Err(invalid("cache parent is not a directory"));
            }
            verify_acl(ancestor, sid, REPLACE_RIGHTS)?;
        }
        Ok(())
    })
}

pub(super) fn verify_entry(path: &Path, metadata: &Metadata) -> io::Result<()> {
    reject_reparse_point(metadata)?;
    with_user_sid(|sid| {
        verify_acl(
            path,
            sid,
            REPLACE_RIGHTS | FILE_APPEND_DATA | FILE_READ_DATA | GENERIC_READ,
        )
    })
}

// A parent can allow creating sibling directories (the default ACL on C:\)
// without granting the ability to replace an existing verified child.
const REPLACE_RIGHTS: u32 = DELETE
    | FILE_DELETE_CHILD
    | FILE_WRITE_ATTRIBUTES
    | FILE_WRITE_DATA
    | FILE_WRITE_EA
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

fn with_user_sid<T>(f: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    let mut handle = null_mut();
    // SAFETY: the output handle is writable and the process handle is valid.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Token(handle);
    // An aligned buffer large enough for TOKEN_USER and the maximum-size SID.
    let mut user = [0usize; 32];
    let mut len = 0;
    // SAFETY: user is aligned and writable for the given byte count.
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &mut len,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call initialized TOKEN_USER and its SID in user.
    let sid = unsafe { user.as_ptr().cast::<TOKEN_USER>().read().User.Sid };
    f(sid)
}

fn verify_acl(path: &Path, user: PSID, disallowed: u32) -> io::Result<()> {
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(invalid("cache path contains a null character"));
    }
    name.push(0);
    let mut owner = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: name is null terminated and the requested outputs are writable.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor = Descriptor(descriptor);
    if dacl.is_null() || !trusted_sid(owner, user) {
        return Err(invalid(
            "cache path has no restrictive DACL or has an untrusted owner",
        ));
    }
    // SAFETY: the non-null ACL lives in the descriptor until this function returns.
    for i in 0..u32::from(unsafe { (*dacl).AceCount }) {
        let mut ace = null_mut();
        // SAFETY: i is bounded by AceCount and ace is writable.
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful GetAce returns an ACE with an initialized header.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => {
                // SAFETY: AceType identifies the layout; SidStart is an inline
                // SID, validated by Windows as part of the returned ACL.
                let (mask, sid) = unsafe {
                    let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                    (
                        (*allowed).Mask,
                        ptr::addr_of!((*allowed).SidStart).cast_mut().cast(),
                    )
                };
                if mask & disallowed != 0 && !trusted_sid(sid, user) {
                    return Err(invalid("cache path ACL grants access to another principal"));
                }
            }
            ACCESS_DENIED_ACE_TYPE => (),
            _ => return Err(invalid("cannot verify this cache path ACE type")),
        }
    }
    Ok(())
}

fn trusted_sid(sid: PSID, user: PSID) -> bool {
    // SAFETY: non-null SIDs come from a live token or security descriptor;
    // TRUSTED_INSTALLER is a correctly aligned binary service SID.
    !sid.is_null()
        && unsafe {
            EqualSid(sid, user) != 0
                || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                || EqualSid(sid, ptr::from_ref(&TRUSTED_INSTALLER).cast_mut().cast()) != 0
        }
}

#[repr(C)]
struct ServiceSid {
    revision: u8,
    count: u8,
    authority: [u8; 6],
    subauthorities: [u32; 6],
}

// The Windows servicing account owns the root of standard system volumes.
static TRUSTED_INSTALLER: ServiceSid = ServiceSid {
    revision: 1,
    count: 6,
    authority: [0, 0, 0, 0, 0, 5],
    subauthorities: [
        80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
    ],
};

#[cfg(test)]
mod tests {
    use std::{fs, process::Command};

    use super::super::Cache;
    use crate::test_support::cache_workspace;

    #[test]
    fn test_cache_rejects_windows_acl_writable_by_other_users() {
        let workspace = cache_workspace();
        let dir = workspace.path().join("cache");
        assert!(Cache::at(dir.clone()).is_trusted());

        // Change only the isolated fixture. Use the well-known Everyone SID
        // rather than its localized name.
        let status = Command::new("icacls.exe")
            .arg(&dir)
            .args(["/grant", "*S-1-1-0:(W)"])
            .output()
            .expect("set fixture DACL");
        assert!(status.status.success(), "{status:?}");
        assert!(!Cache::at(dir.clone()).is_trusted());
        assert!(!Cache::at(dir.join("child")).is_trusted());
        assert!(fs::symlink_metadata(dir.join("child")).is_err());
    }
}
