//! User-scoped Data Protection API. No machine-wide key or interactive prompts.
use anyhow::{ensure, Result};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::*;

pub(crate) fn dpapi(input: &mut [u8], encrypt: bool) -> Result<Vec<u8>> {
    ensure!(!input.is_empty(), "Missing credential data");
    let source = CRYPT_INTEGER_BLOB { cbData: input.len().try_into()?, pbData: input.as_mut_ptr() };
    let mut result = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    // SAFETY: source points to the live input slice. Windows writes its own allocated
    // buffer to result, which is copied before it is released exactly once.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(&source, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut result)
        } else {
            CryptUnprotectData(&source, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut result)
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(!result.pbData.is_null(), "Windows returned an empty credential");
        let bytes = std::slice::from_raw_parts(result.pbData, result.cbData as usize).to_vec();
        LocalFree(result.pbData.cast());
        Ok(bytes)
    }
}

/// Silence interactive console input and restore it even on a failed read.
pub(crate) fn hidden_input(read: impl FnOnce() -> Result<String>) -> Result<String> {
    use windows_sys::Win32::System::Console::*;
    // SAFETY: the standard input handle belongs to the process and is only borrowed.
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut mode = 0;
    ensure!(
        // SAFETY: mode is a valid out parameter, and the retrieved flags belong to this handle.
        unsafe { GetConsoleMode(handle, &mut mode) != 0 && SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT) != 0 },
        "Could not hide password input. Run ds in a Windows console."
    );
    let value = read();
    // SAFETY: restore the same handle's previously retrieved mode.
    ensure!(unsafe { SetConsoleMode(handle, mode) != 0 }, "Could not restore console input mode");
    println!();
    value
}
