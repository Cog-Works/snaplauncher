//! Minimal HTTPS GET and download over WinHTTP, and SHA-256 helpers.
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::path::Path;
use std::ptr;
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_HASH_LENGTH, BCRYPT_OBJECT_LENGTH,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptGetProperty, BCryptHashData,
    BCryptOpenAlgorithmProvider,
};
use windows::core::{HSTRING, PCWSTR};

const TIMEOUT_MS: i32 = 5_000;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;
const FILE_CHUNK_BYTES: usize = 64 * 1024;

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle was returned by a WinHTTP open call and is closed once.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

struct Request {
    request: Handle,
    // Kept alive until the request handle is closed.
    _connection: Handle,
    _session: Handle,
}

fn open_sent_request(host: &str, path: &str, agent: &str) -> io::Result<Request> {
    let agent = HSTRING::from(agent);
    // SAFETY: the agent string outlives the call; null proxy names select automatic proxy resolution.
    let session = unsafe {
        WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        return Err(io::Error::last_os_error());
    }
    let session = Handle(session);
    // SAFETY: session is a valid WinHTTP session handle.
    unsafe { WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) }?;
    let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS.to_ne_bytes();
    // SAFETY: session is valid and policy is a DWORD option value.
    unsafe {
        WinHttpSetOption(
            Some(session.0 as *const core::ffi::c_void),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy),
        )
    }?;
    let host_wide = HSTRING::from(host);
    // SAFETY: session and host string are valid; port 443 with a secure request uses HTTPS.
    let connection =
        unsafe { WinHttpConnect(session.0, &host_wide, INTERNET_DEFAULT_HTTPS_PORT, 0) };
    if connection.is_null() {
        return Err(io::Error::last_os_error());
    }
    let connection = Handle(connection);
    let verb = HSTRING::from("GET");
    let path_wide = HSTRING::from(path);
    // SAFETY: connection, verb and path are valid; WINHTTP_FLAG_SECURE enforces HTTPS.
    let request = unsafe {
        WinHttpOpenRequest(
            connection.0,
            &verb,
            &path_wide,
            PCWSTR::null(),
            PCWSTR::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request.is_null() {
        return Err(io::Error::last_os_error());
    }
    let request = Handle(request);
    // SAFETY: request is a valid request handle; no headers or body are sent.
    unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }?;
    // SAFETY: request handle is valid after sending.
    unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) }?;
    let mut status = 0u32;
    let mut status_len = size_of::<u32>() as u32;
    // SAFETY: status and status_len are valid; the query writes a u32 status code.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut status_len,
            ptr::null_mut(),
        )
    }?;
    if status != 200 {
        return Err(io::Error::other(format!("HTTP {status}")));
    }
    Ok(Request {
        request,
        _connection: connection,
        _session: session,
    })
}

/// Performs an HTTPS GET and returns the body of a 200 response, up to 1 MiB.
pub fn get(host: &str, path: &str, agent: &str) -> io::Result<Vec<u8>> {
    let request = open_sent_request(host, path, agent)?;
    let mut body = Vec::new();
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    loop {
        let mut read = 0u32;
        // SAFETY: buffer points to READ_CHUNK_BYTES writable bytes; read receives the count.
        unsafe {
            WinHttpReadData(
                request.request.0,
                buffer.as_mut_ptr().cast(),
                READ_CHUNK_BYTES as u32,
                &mut read,
            )
        }?;
        if read == 0 {
            break;
        }
        let read = read as usize;
        if body.len() + read > MAX_BODY_BYTES {
            return Err(io::Error::other("HTTP response is too large"));
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Ok(body)
}

/// Downloads an `https://` URL into `dest`, following redirects and refusing
/// bodies over `max_bytes`. A partial file is removed on any error.
pub fn download(url: &str, agent: &str, dest: &Path, max_bytes: u64) -> io::Result<u64> {
    let (host, path) = split_https_url(url).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "download URL must start with https://",
        )
    })?;
    let request = open_sent_request(host, path, agent)?;
    let result = write_download(&request, dest, max_bytes);
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn write_download(request: &Request, dest: &Path, max_bytes: u64) -> io::Result<u64> {
    let mut file = File::create(dest)?;
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    let mut written = 0u64;
    loop {
        let mut read = 0u32;
        // SAFETY: buffer points to READ_CHUNK_BYTES writable bytes; read receives the count.
        unsafe {
            WinHttpReadData(
                request.request.0,
                buffer.as_mut_ptr().cast(),
                READ_CHUNK_BYTES as u32,
                &mut read,
            )
        }?;
        if read == 0 {
            break;
        }
        let read = read as usize;
        written = written
            .checked_add(read as u64)
            .filter(|total| *total <= max_bytes)
            .ok_or_else(|| io::Error::other("the download is too large"))?;
        file.write_all(&buffer[..read])?;
    }
    file.flush()?;
    Ok(written)
}

fn split_https_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(index) if index > 0 => (&rest[..index], &rest[index..]),
        Some(_) => return None,
        None if rest.is_empty() => return None,
        None => (rest, "/"),
    };
    if host.contains(['?', '#']) {
        return None;
    }
    Some((host, path))
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_digest(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (slot, word) in w.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let a = w[i - 15];
            let b = w[i - 2];
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut out = [0u8; 32];
    for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *slot = word.to_be_bytes();
    }
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Lowercase hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&sha256_digest(data))
}

struct Algorithm(BCRYPT_ALG_HANDLE);

impl Drop for Algorithm {
    fn drop(&mut self) {
        // SAFETY: the guard owns this algorithm provider handle and closes it once.
        let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
    }
}

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: the guard owns this hash handle and destroys it once.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

fn bcrypt_u32_property(handle: BCRYPT_HANDLE, property: PCWSTR) -> io::Result<u32> {
    let mut buffer = [0u8; size_of::<u32>()];
    let mut result = 0u32;
    // SAFETY: handle is valid; buffer receives the DWORD property and result its size.
    unsafe { BCryptGetProperty(handle, property, Some(&mut buffer), &mut result, 0) }.ok()?;
    Ok(u32::from_ne_bytes(buffer))
}

/// Lowercase hex SHA-256 of the file at `path`.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut algorithm = BCRYPT_ALG_HANDLE::default();
    // SAFETY: algorithm is a valid out-pointer; SHA-256 needs no implementation name.
    unsafe {
        BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .ok()?;
    let algorithm = Algorithm(algorithm);
    let object_len = bcrypt_u32_property(algorithm.0.into(), BCRYPT_OBJECT_LENGTH)?;
    let hash_len = bcrypt_u32_property(algorithm.0.into(), BCRYPT_HASH_LENGTH)?;
    let mut object = vec![0u8; object_len as usize];
    let mut raw_hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: algorithm is open and object is a live buffer of the queried length.
    unsafe { BCryptCreateHash(algorithm.0, &mut raw_hash, Some(&mut object), None, 0) }.ok()?;
    let hash = Hash(raw_hash);
    let mut file = File::open(path)?;
    let mut buffer = [0u8; FILE_CHUNK_BYTES];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        // SAFETY: hash is valid; buffer[..read] is the next chunk of input.
        unsafe { BCryptHashData(hash.0, &buffer[..read], 0) }.ok()?;
    }
    let mut digest = vec![0u8; hash_len as usize];
    // SAFETY: hash is valid and digest has the queried hash length.
    unsafe { BCryptFinishHash(hash.0, &mut digest, 0) }.ok()?;
    Ok(hex_lower(&digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn sha256_file_matches_sha256_hex() {
        let path =
            std::env::temp_dir().join(format!("snaplauncher-test-sha-{}.txt", std::process::id()));
        let data = b"the quick brown fox jumps over the lazy dog";
        std::fs::write(&path, data).expect("write temp file");
        let digest = sha256_file(&path).expect("hash file");
        let _ = std::fs::remove_file(&path);
        assert_eq!(digest, sha256_hex(data));
    }

    #[test]
    fn https_urls_split_into_host_and_path() {
        assert_eq!(
            split_https_url("https://api.example.com/v1/latest?base=USD"),
            Some(("api.example.com", "/v1/latest?base=USD"))
        );
        assert_eq!(
            split_https_url("https://example.com"),
            Some(("example.com", "/"))
        );
        assert_eq!(split_https_url("http://example.com/a"), None);
        assert_eq!(split_https_url("https:///a"), None);
    }
}
