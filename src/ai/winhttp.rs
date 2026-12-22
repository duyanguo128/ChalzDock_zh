use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, URL_COMPONENTS,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u32,
    pub body: String,
}

/// Resolve an HTTP(S) proxy from the conventional environment variables.
/// WinHTTP's AUTOMATIC_PROXY only reads the WinINET/system proxy settings and
/// ignores HTTP_PROXY/HTTPS_PROXY, so in environments that rely on an env proxy
/// (e.g. a local forwarding proxy) every request would otherwise fail. Returns
/// the `host:port` form WinHttpOpen expects, stripping any `http://` scheme and
/// trailing path. HTTPS_PROXY wins over HTTP_PROXY.
fn env_proxy() -> Option<String> {
    let raw = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))?;
    parse_proxy_value(&raw)
}

fn parse_proxy_value(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("http://") {
        s = rest;
    } else if let Some(rest) = s.strip_prefix("https://") {
        s = rest;
    }
    // Drop credentials and any path/query, keep only host:port.
    let authority = s.split('/').next().unwrap_or(s);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.is_empty() {
        None
    } else {
        Some(host_port.to_string())
    }
}

/// Zero-dependency native Windows HTTPS client via WinHTTP (uses OS TLS & proxy automatically).
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse, String> {
    let response = open_response(method, url, headers, body, false)?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 65_536];
    while bytes.len() <= 2 * 1024 * 1024 {
        let read = response.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(HttpResponse {
        status: response.status,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

pub fn download_file(
    url: &str,
    headers: &[(&str, &str)],
    max_bytes: usize,
    dest: &Path,
) -> Result<u64, String> {
    if !url.starts_with("https://") {
        return Err("Update downloads require HTTPS".into());
    }
    let response = open_response("GET", url, headers, None, true)?;
    if response.status != 200 {
        return Err(format!("Update download returned HTTP {}", response.status));
    }

    let mut file = create_download(dest).map_err(|err| format!("Create download: {err}"))?;
    let result = (|| {
        let mut chunk = [0; 65_536];
        let mut total = 0usize;
        loop {
            let read = response.read(&mut chunk)?;
            if read == 0 {
                file.flush()
                    .map_err(|err| format!("Flush download: {err}"))?;
                return Ok(total as u64);
            }
            if read > max_bytes - total {
                return Err(format!("Update download exceeds {max_bytes} bytes"));
            }
            file.write_all(&chunk[..read])
                .map_err(|err| format!("Write download: {err}"))?;
            total += read;
        }
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

fn create_download(dest: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_creation_cannot_overwrite_an_existing_file() {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let path = std::env::temp_dir().join(format!(
            "chalzdock-download-{:032x}.part",
            u128::from_ne_bytes(nonce)
        ));
        let mut original = File::create_new(&path).unwrap();
        original.write_all(b"original").unwrap();
        drop(original);

        let error = create_download(&path).unwrap_err();
        let contents = fs::read(&path);
        fs::remove_file(path).unwrap();

        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(contents.unwrap(), b"original");
    }

    #[test]
    fn parse_proxy_value_supports_scheme_credentials_and_path() {
        assert_eq!(
            parse_proxy_value("http://127.0.0.1:54788").as_deref(),
            Some("127.0.0.1:54788")
        );
        assert_eq!(
            parse_proxy_value("https://user:pass@proxy.example.com:8080").as_deref(),
            Some("proxy.example.com:8080")
        );
        assert_eq!(
            parse_proxy_value("  127.0.0.1:7897  ").as_deref(),
            Some("127.0.0.1:7897")
        );
        assert_eq!(parse_proxy_value(""), None);
        assert_eq!(parse_proxy_value("   "), None);
    }
}

struct InternetHandle(*mut c_void);

impl InternetHandle {
    fn new(raw: *mut c_void, operation: &str) -> Result<Self, String> {
        if raw.is_null() {
            Err(format!("{operation}: {}", std::io::Error::last_os_error()))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for InternetHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Response {
    // Fields drop in order. Close the request before its parent handles.
    request: InternetHandle,
    _connection: InternetHandle,
    _session: InternetHandle,
    status: u32,
}

impl Response {
    fn read(&self, buffer: &mut [u8]) -> Result<usize, String> {
        let mut read = 0;
        unsafe {
            WinHttpReadData(
                self.request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|err| format!("Read HTTP response: {err}"))?;
        Ok(read as usize)
    }
}

fn open_response(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    https_only: bool,
) -> Result<Response, String> {
    let url_w: Vec<u16> = url.encode_utf16().collect();
    let mut host = [0u16; 256];
    let mut path = [0u16; 2048];
    let mut components = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
        dwHostNameLength: host.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
        dwUrlPathLength: path.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&url_w, 0, &mut components).map_err(|err| format!("Crack URL: {err}"))?;
        let host_w: Vec<_> = host[..components.dwHostNameLength as usize]
            .iter()
            .copied()
            .chain([0])
            .collect();
        let path_w: Vec<_> = path[..components.dwUrlPathLength as usize]
            .iter()
            .copied()
            .chain([0])
            .collect();

        // Prefer an explicit env proxy when present (WinHTTP ignores HTTP(S)_PROXY
        // under AUTOMATIC_PROXY); otherwise fall back to the system/proxy auto-detection.
        let proxy = env_proxy();
        let proxy_w: Vec<u16> = proxy
            .as_deref()
            .map(|p| p.encode_utf16().chain([0]).collect())
            .unwrap_or_default();
        let session = if let Some(ref proxy) = proxy {
            let _ = proxy;
            InternetHandle::new(
                WinHttpOpen(
                    w!("ChalzDock/1.0"),
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                    PCWSTR(proxy_w.as_ptr()),
                    PCWSTR::null(),
                    0,
                ),
                "WinHttpOpen",
            )?
        } else {
            InternetHandle::new(
                WinHttpOpen(
                    w!("ChalzDock/1.0"),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                ),
                "WinHttpOpen",
            )?
        };
        if https_only {
            WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000)
                .map_err(|err| format!("Set download timeouts: {err}"))?;
        } else {
            let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000);
        }

        let connection = InternetHandle::new(
            WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), components.nPort, 0),
            "WinHttpConnect",
        )?;
        let method_w: Vec<_> = method.encode_utf16().chain([0]).collect();
        let flags = if https_only || components.nPort == 443 || url.starts_with("https://") {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let request = InternetHandle::new(
            WinHttpOpenRequest(
                connection.0,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ),
            "WinHttpOpenRequest",
        )?;

        if https_only {
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy),
            )
            .map_err(|err| format!("Set HTTPS redirect policy: {err}"))?;
        }

        for (name, value) in headers {
            let header: Vec<u16> = format!("{name}: {value}\r\n").encode_utf16().collect();
            WinHttpAddRequestHeaders(
                request.0,
                &header,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
            .map_err(|err| format!("Add HTTP request header: {err}"))?;
        }

        let (ptr, len) = body.map_or((None, 0), |bytes| {
            (Some(bytes.as_ptr().cast()), bytes.len() as u32)
        });
        WinHttpSendRequest(request.0, None, ptr, len, len, 0)
            .map_err(|err| format!("Send HTTP request: {err}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|err| format!("Receive HTTP response: {err}"))?;

        let mut status = 0u32;
        let mut status_size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_size,
            std::ptr::null_mut(),
        )
        .map_err(|err| format!("Read HTTP status: {err}"))?;

        Ok(Response {
            request,
            _connection: connection,
            _session: session,
            status,
        })
    }
}
