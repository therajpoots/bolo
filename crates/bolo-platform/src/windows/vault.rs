//! Windows encrypts a secret with a key that belongs to the user's account. On another
//! computer, or for another user, it cannot be read.

use windows::core::w;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

pub fn protect(secret: &[u8]) -> Option<Vec<u8>> {
    let input = blob(secret);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input outlives the call, and Windows allocates the output.
    unsafe {
        CryptProtectData(
            &input,
            w!("Bolo"),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .ok()?;
        Some(take(output))
    }
}

pub fn unprotect(content: &[u8]) -> Option<Vec<u8>> {
    let input = blob(content);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .ok()?;
        Some(take(output))
    }
}

/// Windows only reads from it, although the pointer is not a constant one.
fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// # Safety
/// `blob` must come from one of the two functions above.
unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
    let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_comes_back_and_is_not_readable_before() {
        let secret = b"a token that nobody should see";
        let content = protect(secret).unwrap();
        assert!(!content.windows(8).any(|part| part == &secret[..8]));
        assert_eq!(unprotect(&content).as_deref(), Some(secret.as_slice()));
        assert_eq!(unprotect(b"something else"), None);
    }
}
