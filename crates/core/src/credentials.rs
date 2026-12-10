//! Windows Credential Manager access for API keys and tokens.
//!
//! Only generic credentials whose name starts with [`CREDENTIAL_PREFIX`] can be
//! touched, so Little Guy can never read another program's secrets. Values are
//! stored per user on this machine (not roaming) and come back wrapped in
//! [`Secret`], which never prints.

use crate::config::{is_credential_ref, CREDENTIAL_PREFIX};
use crate::secret::Secret;

/// Largest secret accepted (Credential Manager's blob limit is 2560 bytes).
pub const MAX_SECRET_BYTES: usize = 2048;

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("credential names must start with {CREDENTIAL_PREFIX} (got a name that doesn't)")]
    NotOurs,
    #[error("the secret is empty or longer than {MAX_SECRET_BYTES} bytes")]
    BadSize,
    #[error("Credential Manager error: {0}")]
    Os(String),
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
        CRED_ENUMERATE_FLAGS, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn check(name: &str) -> Result<Vec<u16>, CredentialError> {
        if is_credential_ref(name) {
            Ok(wide(name))
        } else {
            Err(CredentialError::NotOurs)
        }
    }

    pub fn store(name: &str, secret: &Secret) -> Result<(), CredentialError> {
        let target = check(name)?;
        let blob = secret.expose().as_bytes();
        if blob.is_empty() || blob.len() > MAX_SECRET_BYTES {
            return Err(CredentialError::BadSize);
        }
        let user = wide("Little Guy");
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: windows::core::PWSTR(target.as_ptr() as *mut u16),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: windows::core::PWSTR(user.as_ptr() as *mut u16),
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0) }.map_err(|e| CredentialError::Os(e.message()))
    }

    pub fn load(name: &str) -> Result<Option<Secret>, CredentialError> {
        let target = check(name)?;
        let mut out: *mut CREDENTIALW = std::ptr::null_mut();
        match unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut out) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            Err(e) => return Err(CredentialError::Os(e.message())),
        }
        // SAFETY: CredReadW succeeded, so `out` points at a CREDENTIALW we must CredFree.
        let value = unsafe {
            let c = &*out;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let v = String::from_utf8(bytes.to_vec());
            CredFree(out as *const _);
            v
        };
        value
            .map(|v| Some(Secret::new(v)))
            .map_err(|_| CredentialError::Os("stored value is not UTF-8".into()))
    }

    pub fn delete(name: &str) -> Result<bool, CredentialError> {
        let target = check(name)?;
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
            Err(e) => Err(CredentialError::Os(e.message())),
        }
    }

    /// Names of every generic credential Little Guy owns (the values are not read).
    pub fn list() -> Result<Vec<String>, CredentialError> {
        let filter = wide(&format!("{CREDENTIAL_PREFIX}*"));
        let mut count = 0u32;
        let mut items: *mut *mut CREDENTIALW = std::ptr::null_mut();
        match unsafe {
            CredEnumerateW(
                PCWSTR(filter.as_ptr()),
                Some(CRED_ENUMERATE_FLAGS(0)),
                &mut count,
                &mut items,
            )
        } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(Vec::new()),
            Err(e) => return Err(CredentialError::Os(e.message())),
        }
        // SAFETY: CredEnumerateW succeeded: `items` holds `count` pointers, freed once.
        let names = unsafe {
            let list = std::slice::from_raw_parts(items, count as usize);
            let names: Vec<String> = list
                .iter()
                .map(|&c| &*c)
                .filter(|c| c.Type == CRED_TYPE_GENERIC)
                .filter_map(|c| c.TargetName.to_string().ok())
                .filter(|n| is_credential_ref(n))
                .collect();
            CredFree(items as *const _);
            names
        };
        Ok(names)
    }
}

#[cfg(windows)]
pub use imp::{delete, list, load, store};

/// Delete every credential Little Guy saved (used by the uninstaller's
/// "delete my data"). Returns how many were removed.
#[cfg(windows)]
pub fn delete_all() -> Result<usize, CredentialError> {
    let mut n = 0;
    for name in list()? {
        if delete(&name)? {
            n += 1;
        }
    }
    Ok(n)
}

/// True if a secret is stored under `name` (the value itself is dropped at once).
#[cfg(windows)]
pub fn exists(name: &str) -> Result<bool, CredentialError> {
    Ok(load(name)?.is_some())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn refuses_other_programs_credentials() {
        assert!(matches!(
            load("git:https://github.com"),
            Err(CredentialError::NotOurs)
        ));
        assert!(matches!(
            delete("MicrosoftAccount:x"),
            Err(CredentialError::NotOurs)
        ));
        assert!(matches!(
            store("TERMSRV/host", &Secret::new("x")),
            Err(CredentialError::NotOurs)
        ));
    }

    #[test]
    fn refuses_empty_and_oversize_secrets() {
        assert!(matches!(
            store("LittleGuy/t", &Secret::new("")),
            Err(CredentialError::BadSize)
        ));
        let big = "x".repeat(MAX_SECRET_BYTES + 1);
        assert!(matches!(
            store("LittleGuy/t", &Secret::new(big)),
            Err(CredentialError::BadSize)
        ));
    }

    /// Touches the real Credential Manager of the account running the tests
    /// (creates and deletes one entry), so it only runs when asked:
    /// `cargo test -p littleguy-core -- --ignored`.
    #[test]
    #[ignore]
    fn round_trip_in_real_vault() {
        let name = format!("LittleGuy/test-{}", crate::EventId::random());
        assert!(load(&name).unwrap().is_none());
        store(&name, &Secret::new("not-a-real-key-123")).unwrap();
        assert_eq!(load(&name).unwrap().unwrap().expose(), "not-a-real-key-123");
        assert!(exists(&name).unwrap());
        assert!(delete(&name).unwrap());
        assert!(!delete(&name).unwrap());
        assert!(load(&name).unwrap().is_none());
    }
}
