#[cfg(windows)]
pub(crate) fn restrict(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::{Authorization::*, *};
    // Disable inheritance and allow the file owner and SYSTEM only.
    let rules: Vec<u16> = "D:P(A;;FA;;;OW)(A;;FA;;;SY)\0".encode_utf16().collect();
    let mut descriptor = null_mut();
    // SAFETY: rules is terminated and the descriptor output is valid until LocalFree.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
    // SAFETY: the descriptor owns the ACL and remains live for SetSecurityInfo. The file
    // handle is borrowed and was opened with WRITE_DAC. No null ACL is ever installed.
    unsafe {
        let ok = GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted);
        let result = if ok == 0 || present == 0 || acl.is_null() {
            Err(std::io::Error::other("Missing private file permissions"))
        } else {
            let status = SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                acl,
                null(),
            );
            if status == 0 {
                Ok(())
            } else {
                Err(std::io::Error::from_raw_os_error(status as i32))
            }
        };
        LocalFree(descriptor);
        result
    }
}
#[cfg(unix)]
pub(crate) fn restrict(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))
}
