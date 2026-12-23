//! A P-256 key that the Secure Enclave of a Mac made and never gives away.
//!
//! What the app keeps is a sealed key, which works only on this Mac. macOS asks nothing when another
//! build of the app uses it. The Keychain asks for the user's password then, unless Apple knows the
//! developer: it keeps the hash of the build that made an entry.

/// A sealed key.
#[derive(Clone)]
pub struct Key(Vec<u8>);

impl Key {
    /// Nothing where there is no Secure Enclave.
    pub fn make() -> Option<Self> {
        system::make().map(Self)
    }

    /// Nothing if this Mac did not seal it.
    pub fn open(sealed: Vec<u8>) -> Option<Self> {
        let key = Self(sealed);
        key.public().map(|_| key)
    }

    pub fn sealed(&self) -> &[u8] {
        &self.0
    }

    /// The public key: 4, and then both halves of the point.
    pub fn public(&self) -> Option<[u8; 65]> {
        system::public(&self.0)?.try_into().ok()
    }

    /// An ECDSA signature over the SHA-256 hash of a text, as two numbers of 32 bytes.
    pub fn sign(&self, text: &[u8]) -> Option<[u8; 64]> {
        system::sign(&self.0, text)?.try_into().ok()
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub fn make() -> Option<Vec<u8>> {
        None
    }

    pub fn public(_: &[u8]) -> Option<Vec<u8>> {
        None
    }

    pub fn sign(_: &[u8], _: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(target_os = "macos")]
mod system {
    // `enclave.swift` has these.
    unsafe extern "C" {
        fn taut_enclave_make(out: *mut u8, size: isize) -> isize;
        fn taut_enclave_public(key: *const u8, length: isize, out: *mut u8, size: isize) -> isize;
        fn taut_enclave_sign(
            key: *const u8,
            length: isize,
            text: *const u8,
            count: isize,
            out: *mut u8,
            size: isize,
        ) -> isize;
    }

    /// A sealed key has 284 bytes on macOS 27.
    const SIZE: usize = 4096;

    fn filled(fill: impl FnOnce(*mut u8, isize) -> isize) -> Option<Vec<u8>> {
        let mut out = vec![0; SIZE];
        let size = fill(out.as_mut_ptr(), SIZE as isize);
        out.truncate(usize::try_from(size).ok()?);
        Some(out)
    }

    pub fn make() -> Option<Vec<u8>> {
        // SAFETY: it writes at most `size` bytes to `out`.
        filled(|out, size| unsafe { taut_enclave_make(out, size) })
    }

    pub fn public(key: &[u8]) -> Option<Vec<u8>> {
        let length = key.len() as isize;
        // SAFETY: as above, and it reads the `length` bytes of `key`, which outlives the call.
        filled(|out, size| unsafe { taut_enclave_public(key.as_ptr(), length, out, size) })
    }

    pub fn sign(key: &[u8], text: &[u8]) -> Option<Vec<u8>> {
        let (length, count) = (key.len() as isize, text.len() as isize);
        // SAFETY: as above, for `key` and `text`.
        filled(|out, size| unsafe {
            taut_enclave_sign(key.as_ptr(), length, text.as_ptr(), count, out, size)
        })
    }
}
