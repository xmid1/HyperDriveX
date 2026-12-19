//! Windows Data Protection API (DPAPI) wrapper for service-owned secrets.
//!
//! On Windows, [`protect`] and [`unprotect`] call `CryptProtectData` and
//! `CryptUnprotectData` without `CRYPTPROTECT_LOCAL_MACHINE`, so ciphertext is
//! bound to the Windows account that created it. When the HyperDrive service
//! runs as `LocalSystem`, the ciphertext can only be unprotected in that
//! service account context on the same machine (DPAPI also enforces the user's
//! logon credentials / machine secret).
//!
//! The plaintext output buffer allocated by DPAPI is copied into a Rust `Vec`
//! and then zeroized before the allocation is freed.

use std::fmt;

use zeroize::Zeroize;

/// Optional application-specific entropy used to domain-separate DPAPI blobs.
pub const SERVICE_ENTROPY: &[u8] = b"HyperDriveX-DPAPI-V1";

/// Errors returned by DPAPI protection helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DpapiError {
    /// The input was empty.
    EmptyInput,
    /// DPAPI is only available on Windows.
    UnsupportedPlatform,
    /// The Windows API returned an error code.
    Windows(u32),
}

impl fmt::Display for DpapiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => formatter.write_str("DPAPI input must not be empty"),
            Self::UnsupportedPlatform => {
                formatter.write_str("Windows DPAPI is unavailable on this platform")
            }
            Self::Windows(code) => write!(formatter, "Windows DPAPI call failed (error {code})"),
        }
    }
}

impl std::error::Error for DpapiError {}

/// Encrypts `plaintext` with the current Windows user's DPAPI master key.
///
/// `entropy` is optional additional secret data mixed into protection; both
/// protection and unprotection must use the same entropy value.
pub fn protect(plaintext: &[u8], entropy: Option<&[u8]>) -> Result<Vec<u8>, DpapiError> {
    if plaintext.is_empty() {
        return Err(DpapiError::EmptyInput);
    }
    platform::protect(plaintext, entropy)
}

/// Decrypts a blob previously produced by [`protect`] with the same entropy.
pub fn unprotect(ciphertext: &[u8], entropy: Option<&[u8]>) -> Result<Vec<u8>, DpapiError> {
    if ciphertext.is_empty() {
        return Err(DpapiError::EmptyInput);
    }
    platform::unprotect(ciphertext, entropy)
}

/// Zeroizes a byte buffer in place.
pub fn zeroize_bytes(bytes: &mut [u8]) {
    bytes.zeroize();
}

#[cfg(not(windows))]
mod platform {
    use super::DpapiError;

    pub(super) fn protect(
        _plaintext: &[u8],
        _entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, DpapiError> {
        Err(DpapiError::UnsupportedPlatform)
    }

    pub(super) fn unprotect(
        _ciphertext: &[u8],
        _entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, DpapiError> {
        Err(DpapiError::UnsupportedPlatform)
    }
}

#[cfg(windows)]
mod platform {
    use std::ptr;

    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };

    use super::DpapiError;

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;
    const MAX_DPAPI_BLOB_LEN: u32 = 64 * 1024 * 1024;

    fn blob_from_slice(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, DpapiError> {
        let len = u32::try_from(bytes.len()).map_err(|_| DpapiError::Windows(87))?;
        if len > MAX_DPAPI_BLOB_LEN {
            return Err(DpapiError::Windows(87));
        }
        // DPAPI does not modify the input buffer; the cast drops constness for
        // the Windows struct field only and the pointer is never written
        // through while the call is in progress.
        Ok(CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    fn take_output(output: CRYPT_INTEGER_BLOB) -> Result<Vec<u8>, DpapiError> {
        if output.pbData.is_null() {
            return Err(DpapiError::Windows(13));
        }
        let len = usize::try_from(output.cbData).map_err(|_| DpapiError::Windows(13))?;
        let mut result = vec![0u8; len];
        // SAFETY: DPAPI returned `output.pbData` pointing to at least
        // `output.cbData` initialized bytes allocated with `LocalAlloc`; we
        // copy into an owned Vec before freeing and zeroizing the buffer.
        #[allow(unsafe_code)]
        unsafe {
            if len != 0 {
                ptr::copy_nonoverlapping(output.pbData, result.as_mut_ptr(), len);
            }
            ptr::write_bytes(output.pbData, 0, len);
            LocalFree(output.pbData.cast());
        }
        Ok(result)
    }

    #[allow(unsafe_code)]
    pub(super) fn protect(plaintext: &[u8], entropy: Option<&[u8]>) -> Result<Vec<u8>, DpapiError> {
        let input = blob_from_slice(plaintext)?;
        let entropy_blob = match entropy {
            Some(bytes) if !bytes.is_empty() => Some(blob_from_slice(bytes)?),
            _ => None,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: `input` and optional `entropy_blob` reference live slices for
        // the duration of the call. `output` is a valid out pointer; DPAPI
        // writes a LocalAlloc-allocated buffer that we own and free in
        // `take_output`. UI is forbidden so the call cannot prompt the user.
        let success = unsafe {
            let entropy_ptr = entropy_blob
                .as_ref()
                .map_or(ptr::null(), |blob| blob as *const CRYPT_INTEGER_BLOB);
            CryptProtectData(
                &input,
                ptr::null(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if success == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last error.
            let code = unsafe { GetLastError() };
            return Err(DpapiError::Windows(code));
        }
        take_output(output)
    }

    #[allow(unsafe_code)]
    pub(super) fn unprotect(
        ciphertext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, DpapiError> {
        let input = blob_from_slice(ciphertext)?;
        let entropy_blob = match entropy {
            Some(bytes) if !bytes.is_empty() => Some(blob_from_slice(bytes)?),
            _ => None,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: identical lifetime/ownership reasoning as in `protect`.
        let success = unsafe {
            let entropy_ptr = entropy_blob
                .as_ref()
                .map_or(ptr::null(), |blob| blob as *const CRYPT_INTEGER_BLOB);
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if success == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last error.
            let code = unsafe { GetLastError() };
            return Err(DpapiError::Windows(code));
        }
        take_output(output)
    }
}

#[cfg(all(test, windows))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{protect, unprotect, DpapiError, SERVICE_ENTROPY};

    #[test]
    fn roundtrip_with_and_without_entropy() {
        let secret = b"hyperdrive service identity bundle";
        let blob = protect(secret, Some(SERVICE_ENTROPY)).unwrap();
        assert_ne!(blob, secret);
        assert_eq!(unprotect(&blob, Some(SERVICE_ENTROPY)).unwrap(), secret);

        let unbound = protect(secret, None).unwrap();
        assert_eq!(unprotect(&unbound, None).unwrap(), secret);
        assert!(matches!(
            unprotect(&unbound, Some(SERVICE_ENTROPY)),
            Err(DpapiError::Windows(_))
        ));
        assert!(matches!(
            unprotect(&blob, Some(b"wrong entropy")),
            Err(DpapiError::Windows(_))
        ));
    }

    #[test]
    fn tampered_blob_and_empty_inputs_are_rejected() {
        let blob = protect(b"secret", Some(SERVICE_ENTROPY)).unwrap();
        let mut tampered = blob.clone();
        tampered[0] ^= 0xff;
        assert!(matches!(
            unprotect(&tampered, Some(SERVICE_ENTROPY)),
            Err(DpapiError::Windows(_))
        ));
        assert_eq!(protect(&[], None), Err(DpapiError::EmptyInput));
        assert_eq!(unprotect(&[], None), Err(DpapiError::EmptyInput));
    }
}
