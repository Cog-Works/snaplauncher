//! Minimal HTTPS GET over WinHTTP.
use std::io;
use std::mem::size_of;
use std::ptr;
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR};

const TIMEOUT_MS: i32 = 5_000;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle was returned by a WinHTTP open call and is closed once.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// Performs an HTTPS GET and returns the body of a 200 response, up to 1 MiB.
pub fn get(host: &str, path: &str, agent: &str) -> io::Result<Vec<u8>> {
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
    let mut body = Vec::new();
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    loop {
        let mut read = 0u32;
        // SAFETY: buffer points to READ_CHUNK_BYTES writable bytes; read receives the count.
        unsafe {
            WinHttpReadData(
                request.0,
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
