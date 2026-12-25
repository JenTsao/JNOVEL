use std::fs::File;
use std::io;
use std::path::Path;

/// Tightens file permissions so only the current owner (and SYSTEM on Windows)
/// can read/write sensitive configuration files (e.g. proxy credentials or keys).
pub fn restrict_file_permissions(path: &Path) -> io::Result<()> {
    platform::restrict(path)
}

/// Validates that `path` is a regular file (not a symlink/reparse point or directory).
pub fn ensure_regular_file(path: &Path) -> io::Result<File> {
    platform::open_regular(path)
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{GENERIC_READ, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SE_FILE_OBJECT, SetSecurityInfo,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, WRITE_DAC,
    };

    // Protected DACL granting full control only to Owner Rights (OW) and Local System (SY).
    const PRIVATE_DACL: &str = "D:P(A;;FA;;;OW)(A;;FA;;;SY)";

    pub(super) fn open_regular(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .access_mode(GENERIC_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "configuration must be a regular file",
            ));
        }
        Ok(file)
    }

    pub(super) fn restrict(path: &Path) -> io::Result<()> {
        let file = OpenOptions::new()
            .access_mode(GENERIC_READ | WRITE_DAC)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to change permissions on non-regular file",
            ));
        }

        let sddl: Vec<u16> = PRIVATE_DACL
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: `sddl` is NUL-terminated UTF-16; returned descriptor is freed with `LocalFree`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = null_mut();
        let res = unsafe {
            if GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) == 0
                || present == 0
            {
                Err(io::Error::last_os_error())
            } else {
                let status = SetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    dacl,
                    null_mut(),
                );
                if status == 0 {
                    Ok(())
                } else {
                    Err(io::Error::from_raw_os_error(status as i32))
                }
            }
        };
        unsafe {
            LocalFree(descriptor.cast());
        }
        res
    }
}

#[cfg(unix)]
mod platform {
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    pub(super) fn open_regular(path: &Path) -> io::Result<File> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "configuration must be a regular file",
            ));
        }
        OpenOptions::new().read(true).open(path)
    }

    pub(super) fn restrict(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to change permissions on non-regular file",
            ));
        }
        let mut perms = meta.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_and_validates_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("secret.toml");
        std::fs::write(&file_path, "token = \"test\"").unwrap();
        restrict_file_permissions(&file_path).unwrap();
        let f = ensure_regular_file(&file_path).unwrap();
        assert!(f.metadata().unwrap().is_file());
    }
}
