#[cfg(windows)]
pub(crate) mod vault {
    use anyhow::Result;
    use anyhow::{ensure, Context};
    use serde_json::Value;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Credentials::*;

    fn target(id: &str) -> Vec<u16> {
        format!("devstack/{id}\0").encode_utf16().collect()
    }
    pub fn write(id: &str, value: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        ensure!(
            bytes.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
            "Secrets exceed the Windows credential size limit. Shorten the token or keep local storage."
        );
        let mut name = target(id);
        // SAFETY: an all-zero CREDENTIALW has null optional pointers and no attributes.
        let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
        cred.Type = CRED_TYPE_GENERIC;
        cred.TargetName = name.as_mut_ptr();
        cred.CredentialBlobSize = bytes.len() as u32;
        cred.CredentialBlob = bytes.as_mut_ptr();
        cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
        // SAFETY: name is NUL terminated and the sized blob stays live throughout the call.
        if unsafe { CredWriteW(&cred, 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
    pub fn read(id: &str) -> Result<Value> {
        let mut ptr = null_mut();
        // SAFETY: CredReadW writes the system allocation to the provided pointer on success.
        if unsafe { CredReadW(target(id).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: read the sized buffer while the credential allocation is owned, then free it once.
        let result = unsafe {
            let value = if (*ptr).CredentialBlob.is_null() {
                None
            } else {
                serde_json::from_slice(std::slice::from_raw_parts(
                    (*ptr).CredentialBlob,
                    (*ptr).CredentialBlobSize as usize,
                ))
                .ok()
            };
            CredFree(ptr.cast());
            value
        };
        result.context("Invalid devstack credential")
    }
    pub fn remove(id: &str) -> Result<()> {
        // SAFETY: temporary target string is NUL terminated and valid for the call.
        if unsafe { CredDeleteW(target(id).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

#[cfg(not(windows))]
pub(crate) mod vault {
    use anyhow::Result;
    use serde_json::Value;
    pub fn read(_: &str) -> Result<Value> {
        anyhow::bail!("Windows Credential Manager is unavailable")
    }
    pub fn write(_: &str, _: &Value) -> Result<()> {
        anyhow::bail!("Windows Credential Manager is unavailable")
    }
    pub fn remove(_: &str) -> Result<()> {
        anyhow::bail!("Windows Credential Manager is unavailable")
    }
}
