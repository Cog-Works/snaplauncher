//! Authenticated encryption and secret generation through Windows CNG.
//!
//! Files are encrypted with AES-256-GCM under a key derived from the
//! passphrase with PBKDF2-HMAC-SHA256. The layout is:
//! `"SLE1" + salt[16] + nonce[12] + ciphertext + tag[16]`.
use std::io;
use std::mem::size_of;
use std::ptr;
use windows::Win32::Security::Cryptography::{
    BCRYPT_AES_ALGORITHM, BCRYPT_ALG_HANDLE, BCRYPT_ALG_HANDLE_HMAC_FLAG,
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
    BCRYPT_CHAINING_MODE, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider,
    BCryptDecrypt, BCryptDeriveKeyPBKDF2, BCryptDestroyKey, BCryptEncrypt, BCryptGenRandom,
    BCryptGenerateSymmetricKey, BCryptOpenAlgorithmProvider, BCryptSetProperty,
};
use windows::core::PCWSTR;

const MAGIC: &[u8; 4] = b"SLE1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const KEY_LEN: usize = 32;
const ITERATIONS: u64 = 100_000;
/// Magic plus salt, nonce and tag; the smallest possible encrypted payload.
const MIN_LEN: usize = MAGIC.len() + SALT_LEN + NONCE_LEN + TAG_LEN;
const SALT_AT: usize = MAGIC.len();
const NONCE_AT: usize = SALT_AT + SALT_LEN;
const CIPHERTEXT_AT: usize = NONCE_AT + NONCE_LEN;

const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!@#$%^&*-_=+?";

struct Algorithm(BCRYPT_ALG_HANDLE);

impl Drop for Algorithm {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle came from BCryptOpenAlgorithmProvider and is closed once.
            let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
        }
    }
}

struct Key(BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle came from BCryptGenerateSymmetricKey and is destroyed once.
            let _ = unsafe { BCryptDestroyKey(self.0) };
        }
    }
}

/// Fills `buf` with cryptographically secure random bytes from the system
/// preferred generator.
fn fill_random(buf: &mut [u8]) -> io::Result<()> {
    if buf.is_empty() {
        return Ok(());
    }
    // SAFETY: buf is a writable slice and the system preferred RNG takes no algorithm handle.
    unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(io::Error::other)
}

/// Returns `len` cryptographically secure random bytes.
pub fn random_bytes(len: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    fill_random(&mut bytes)?;
    Ok(bytes)
}

fn pick(alphabet: &[u8]) -> io::Result<u8> {
    let len = alphabet.len();
    if len == 0 || len > 256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid alphabet",
        ));
    }
    // Rejection sampling keeps every character equally likely.
    let cutoff = (256 / len) * len;
    let mut byte = [0u8; 1];
    loop {
        fill_random(&mut byte)?;
        let value = usize::from(byte[0]);
        if value < cutoff {
            return Ok(alphabet[value % len]);
        }
    }
}

fn pick_index(upper: usize) -> io::Result<usize> {
    let upper = u32::try_from(upper)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid range"))?;
    if upper == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid range"));
    }
    let cutoff = u32::MAX - (u32::MAX % upper);
    let mut bytes = [0u8; 4];
    loop {
        fill_random(&mut bytes)?;
        let value = u32::from_le_bytes(bytes);
        if value < cutoff {
            return Ok((value % upper) as usize);
        }
    }
}

/// Returns a random password of `len` characters (8 to 128) from letters,
/// digits and symbols, containing at least one of each.
pub fn random_password(len: usize) -> io::Result<String> {
    if !(8..=128).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "password length must be between 8 and 128",
        ));
    }
    let mut chars = Vec::with_capacity(len);
    chars.push(pick(LETTERS)?);
    chars.push(pick(DIGITS)?);
    chars.push(pick(SYMBOLS)?);
    let mut all = Vec::with_capacity(LETTERS.len() + DIGITS.len() + SYMBOLS.len());
    all.extend_from_slice(LETTERS);
    all.extend_from_slice(DIGITS);
    all.extend_from_slice(SYMBOLS);
    while chars.len() < len {
        chars.push(pick(&all)?);
    }
    // Fisher-Yates shuffle so the required characters aren't always first.
    for index in (1..chars.len()).rev() {
        let other = pick_index(index + 1)?;
        chars.swap(index, other);
    }
    String::from_utf8(chars).map_err(|_| io::Error::other("password was not valid UTF-8"))
}

fn derive_key(passphrase: &str, salt: &[u8]) -> io::Result<[u8; KEY_LEN]> {
    let mut raw = BCRYPT_ALG_HANDLE::default();
    // SAFETY: raw is a valid out-pointer; SHA-256 with the HMAC flag is a PBKDF2 PRF.
    unsafe {
        BCryptOpenAlgorithmProvider(
            &mut raw,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_ALG_HANDLE_HMAC_FLAG,
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    let algorithm = Algorithm(raw);
    let mut key = [0u8; KEY_LEN];
    // SAFETY: algorithm is open and key is a writable buffer of the derived key length.
    unsafe {
        BCryptDeriveKeyPBKDF2(
            algorithm.0,
            Some(passphrase.as_bytes()),
            Some(salt),
            ITERATIONS,
            &mut key,
            0,
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    Ok(key)
}

fn open_aes_gcm() -> io::Result<Algorithm> {
    let mut raw = BCRYPT_ALG_HANDLE::default();
    // SAFETY: raw is a valid out-pointer; AES is a built-in CNG algorithm.
    unsafe {
        BCryptOpenAlgorithmProvider(
            &mut raw,
            BCRYPT_AES_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    let algorithm = Algorithm(raw);
    // The chaining mode property is a NUL-terminated UTF-16 string including the NUL.
    let mode: Vec<u8> = "ChainingModeGCM\0"
        .encode_utf16()
        .flat_map(u16::to_ne_bytes)
        .collect();
    // SAFETY: algorithm is open and mode is the wide string BCryptSetProperty expects.
    unsafe { BCryptSetProperty(algorithm.0.into(), BCRYPT_CHAINING_MODE, &mode, 0) }
        .ok()
        .map_err(io::Error::other)?;
    Ok(algorithm)
}

fn import_key(algorithm: &Algorithm, key: &[u8; KEY_LEN]) -> io::Result<Key> {
    let mut raw = BCRYPT_KEY_HANDLE::default();
    // SAFETY: algorithm is an AES-GCM provider and key is exactly 256 bits long.
    unsafe { BCryptGenerateSymmetricKey(algorithm.0, &mut raw, None, key, 0) }
        .ok()
        .map_err(io::Error::other)?;
    Ok(Key(raw))
}

fn gcm_info(
    nonce: &mut [u8; NONCE_LEN],
    tag: &mut [u8; TAG_LEN],
) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: NONCE_LEN as u32,
        pbAuthData: ptr::null_mut(),
        cbAuthData: 0,
        pbTag: tag.as_mut_ptr(),
        cbTag: TAG_LEN as u32,
        pbMacContext: ptr::null_mut(),
        cbMacContext: 0,
        cbAAD: 0,
        cbData: 0,
        dwFlags: 0,
    }
}

/// Encrypts `plaintext` under `passphrase` with AES-256-GCM and a PBKDF2-derived key.
pub fn encrypt(passphrase: &str, plaintext: &[u8]) -> io::Result<Vec<u8>> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    fill_random(&mut salt)?;
    fill_random(&mut nonce)?;
    let key_bytes = derive_key(passphrase, &salt)?;
    let algorithm = open_aes_gcm()?;
    let key = import_key(&algorithm, &key_bytes)?;
    let mut ciphertext = vec![0u8; plaintext.len()];
    let mut tag = [0u8; TAG_LEN];
    let mut info = gcm_info(&mut nonce, &mut tag);
    let info_ptr = ptr::from_mut(&mut info).cast::<core::ffi::c_void>() as *const core::ffi::c_void;
    let input = (!plaintext.is_empty()).then_some(plaintext);
    let output = (!ciphertext.is_empty()).then_some(ciphertext.as_mut_slice());
    let mut written = 0u32;
    // SAFETY: key is a live AES-GCM key; input and output are valid slices of equal length;
    // info points at the live nonce and tag buffers; GCM takes its parameters in ppaddinginfo
    // and uses no separate IV.
    let status = unsafe {
        BCryptEncrypt(
            key.0,
            input,
            Some(info_ptr),
            None,
            output,
            &mut written,
            BCRYPT_FLAGS(0),
        )
    };
    status.ok().map_err(io::Error::other)?;
    ciphertext.truncate(written as usize);
    let mut out = Vec::with_capacity(MIN_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Returns whether `data` starts with the header of an encrypted file.
pub fn is_encrypted(data: &[u8]) -> bool {
    data.len() >= MIN_LEN && data.starts_with(MAGIC)
}

/// Decrypts data produced by [`encrypt`]. A wrong passphrase or a modified
/// ciphertext yields an `InvalidData` error.
pub fn decrypt(passphrase: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    if !is_encrypted(data) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the data is not an encrypted SnapLauncher file",
        ));
    }
    let salt = &data[SALT_AT..NONCE_AT];
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&data[NONCE_AT..CIPHERTEXT_AT]);
    let tag_start = data.len() - TAG_LEN;
    let ciphertext = &data[CIPHERTEXT_AT..tag_start];
    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&data[tag_start..]);
    let key_bytes = derive_key(passphrase, salt)?;
    let algorithm = open_aes_gcm()?;
    let key = import_key(&algorithm, &key_bytes)?;
    let mut plaintext = vec![0u8; ciphertext.len()];
    let mut info = gcm_info(&mut nonce, &mut tag);
    let info_ptr = ptr::from_mut(&mut info).cast::<core::ffi::c_void>() as *const core::ffi::c_void;
    let input = (!ciphertext.is_empty()).then_some(ciphertext);
    let output = (!plaintext.is_empty()).then_some(plaintext.as_mut_slice());
    let mut written = 0u32;
    // SAFETY: key is a live AES-GCM key; input and output are valid slices of equal length;
    // info points at the live nonce and tag buffers; GCM takes its parameters in ppaddinginfo
    // and uses no separate IV.
    let status = unsafe {
        BCryptDecrypt(
            key.0,
            input,
            Some(info_ptr),
            None,
            output,
            &mut written,
            BCRYPT_FLAGS(0),
        )
    };
    // Any failure here after a valid header means the tag did not verify.
    if status.is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wrong passphrase or corrupted data",
        ));
    }
    plaintext.truncate(written as usize);
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_recovers_plaintext() {
        let data = encrypt("correct horse", b"hello secret world").expect("encrypt");
        assert!(is_encrypted(&data));
        assert_eq!(&data[..4], b"SLE1");
        assert_eq!(data.len(), MIN_LEN + 18);
        let plain = decrypt("correct horse", &data).expect("decrypt");
        assert_eq!(plain, b"hello secret world");
    }

    #[test]
    fn roundtrip_handles_empty_plaintext() {
        let data = encrypt("passphrase", b"").expect("encrypt");
        assert_eq!(data.len(), MIN_LEN);
        assert_eq!(decrypt("passphrase", &data).expect("decrypt"), b"");
    }

    #[test]
    fn encrypting_twice_uses_fresh_salt_and_nonce() {
        let first = encrypt("pass", b"same").expect("encrypt");
        let second = encrypt("pass", b"same").expect("encrypt");
        assert_ne!(first, second);
    }

    #[test]
    fn wrong_passphrase_is_rejected() {
        let data = encrypt("right", b"payload").expect("encrypt");
        let err = decrypt("wrong", &data).expect_err("wrong passphrase fails");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut data = encrypt("right", b"payload").expect("encrypt");
        let last = data.len() - 1;
        data[last] ^= 1;
        let err = decrypt("right", &data).expect_err("tampering fails");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn plain_data_is_not_marked_encrypted() {
        assert!(!is_encrypted(b""));
        assert!(!is_encrypted(b"hello"));
        assert!(!is_encrypted(&[0u8; 64]));
        let err = decrypt("pass", b"hello").expect_err("plain data fails");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn random_password_has_all_character_classes() {
        for len in [8, 16, 64, 128] {
            let password = random_password(len).expect("password");
            assert_eq!(password.len(), len);
            assert!(password.bytes().any(|b| LETTERS.contains(&b)));
            assert!(password.bytes().any(|b| DIGITS.contains(&b)));
            assert!(password.bytes().any(|b| SYMBOLS.contains(&b)));
            assert!(
                password
                    .bytes()
                    .all(|b| LETTERS.contains(&b) || DIGITS.contains(&b) || SYMBOLS.contains(&b))
            );
        }
        assert!(random_password(7).is_err());
        assert!(random_password(129).is_err());
    }

    #[test]
    fn random_bytes_fills_the_buffer() {
        let bytes = random_bytes(32).expect("random");
        assert_eq!(bytes.len(), 32);
        assert_ne!(bytes, vec![0u8; 32]);
        assert_eq!(random_bytes(0).expect("empty"), Vec::<u8>::new());
    }
}
