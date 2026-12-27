//! 系统自带 WinHTTP 的最小 GET/POST 封装：支持 HTTPS 与系统代理，不引入额外网络库。
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    /// 429/503 响应头 Retry-After 换算的毫秒数（无该头则为 0）。
    pub retry_after_ms: u64,
}

fn retry_after_from_req(req: windows_sys::Win32::Foundation::HANDLE, status: u16) -> u64 {
    if status != 429 && status != 503 {
        return 0;
    }
    let name = wide("Retry-After");
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CUSTOM,
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
        )
    };
    if ok == 0 {
        return 0;
    }
    let chars = ((size as usize) / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..chars]);
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if let Ok(secs) = text.parse::<u64>() {
        return secs.saturating_mul(1000).clamp(1000, 300_000);
    }
    0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadReply {
    pub status: u16,
    pub bytes: u64,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "平台地址必须是 http:// 或 https:// 开头的绝对地址",
    )
}

fn parse_with(url: &str, max_rest: usize) -> io::Result<Url> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(invalid());
    };
    if rest.is_empty() || rest.len() > max_rest || rest.chars().any(char::is_control) {
        return Err(invalid());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty()
        || authority.contains(['?', '#', '@', ' ', '\t'])
        || path.contains(['#', ' ', '\t'])
    {
        return Err(invalid());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| invalid())?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(Url {
        secure,
        host: host.to_owned(),
        port,
        path: path.to_owned(),
    })
}

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // The handle was produced by WinHTTP and is closed exactly once here.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn parse(url: &str) -> io::Result<Url> {
    parse_with(url, 700)
}

struct Sent {
    req: Handle,
    _conn: Handle,
    _session: Handle,
    status: u16,
}

fn validate_request(method: &str, headers: &[(&str, &str)]) -> io::Result<()> {
    if !matches!(method, "GET" | "POST") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "仅支持 GET 或 POST",
        ));
    }
    if headers.iter().any(|(k, v)| {
        k.is_empty()
            || k.contains([':', '\r', '\n'])
            || v.contains(['\r', '\n'])
            || k.chars().any(char::is_control)
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "请求头含有控制字符",
        ));
    }
    Ok(())
}

/// 通用发送：错误信息只包含系统错误或固定中文提示，不回显请求头与地址。
fn send_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u32,
    max_url: usize,
) -> io::Result<Sent> {
    validate_request(method, headers)?;
    let u = parse_with(url, max_url)?;
    let agent = wide("CCB-Local-Archive/0.1");
    let mut session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        )
    };
    if session.is_null() {
        session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                null(),
                null(),
                0,
            )
        };
    }
    let session = Handle(session);
    if session.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let receive = timeout_ms.clamp(1000, 60_000) as i32;
    unsafe {
        WinHttpSetTimeouts(session.0, 5000, 5000, 10_000, receive);
    }
    let host = wide(&u.host);
    let conn = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), u.port, 0) });
    if conn.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let verb = wide(method);
    let path = wide(&u.path);
    let flags = if u.secure { WINHTTP_FLAG_SECURE } else { 0 };
    let req = Handle(unsafe {
        WinHttpOpenRequest(
            conn.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        )
    });
    if req.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    if !headers.is_empty() {
        let mut text = String::new();
        for (k, v) in headers {
            text.push_str(k);
            text.push_str(": ");
            text.push_str(v);
            text.push_str("\r\n");
        }
        let h = wide(&text);
        let ok = unsafe {
            WinHttpAddRequestHeaders(
                req.0,
                h.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let len = body.map_or(0, |b| b.len() as u32);
    let ptr = body.map_or(null::<core::ffi::c_void>(), |b| b.as_ptr().cast());
    if unsafe { WinHttpSendRequest(req.0, null(), 0, ptr, len, len, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { WinHttpReceiveResponse(req.0, null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut status: u32 = 0;
    let mut size = 4u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            std::ptr::addr_of_mut!(status).cast(),
            &mut size,
            null_mut(),
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Sent {
        req,
        _conn: conn,
        _session: session,
        status: status as u16,
    })
}

fn read_chunk(req: &Handle, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0u32;
    if unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(got as usize)
}

/// Only GET and POST. Callers must not put credentials in the URL or headers that are logged.
pub fn http(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u32,
) -> io::Result<Reply> {
    if !matches!(method, "GET" | "POST") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "仅支持 GET 或 POST",
        ));
    }
    if headers.iter().any(|(k, v)| {
        k.is_empty()
            || k.contains([':', '\r', '\n'])
            || v.contains(['\r', '\n'])
            || k.chars().any(char::is_control)
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "请求头含有控制字符",
        ));
    }
    let u = parse(url)?;
    let agent = wide("CCB-Local-Archive/0.1");
    let mut session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        )
    };
    if session.is_null() {
        session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                null(),
                null(),
                0,
            )
        };
    }
    let session = Handle(session);
    if session.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    // 解析、连接、发送、接收各有上限；调用方只在用户明确触发或自动值守时调用。
    let receive = timeout_ms.clamp(1000, 60_000) as i32;
    unsafe {
        WinHttpSetTimeouts(session.0, 5000, 5000, 10_000, receive);
    }
    let host = wide(&u.host);
    let conn = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), u.port, 0) });
    if conn.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let verb = wide(method);
    let path = wide(&u.path);
    let flags = if u.secure { WINHTTP_FLAG_SECURE } else { 0 };
    let req = Handle(unsafe {
        WinHttpOpenRequest(
            conn.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        )
    });
    if req.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    if !headers.is_empty() {
        let mut text = String::new();
        for (k, v) in headers {
            text.push_str(k);
            text.push_str(": ");
            text.push_str(v);
            text.push_str("\r\n");
        }
        let h = wide(&text);
        let ok = unsafe {
            WinHttpAddRequestHeaders(
                req.0,
                h.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let len = body.map_or(0, |b| b.len() as u32);
    let ptr = body.map_or(null::<core::ffi::c_void>(), |b| b.as_ptr().cast());
    if unsafe { WinHttpSendRequest(req.0, null(), 0, ptr, len, len, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { WinHttpReceiveResponse(req.0, null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut status: u32 = 0;
    let mut size = 4u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            std::ptr::addr_of_mut!(status).cast(),
            &mut size,
            null_mut(),
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut got = 0u32;
        if unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        if got == 0 {
            break;
        }
        out.extend_from_slice(&buf[..got as usize]);
        if out.len() > 512 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "平台响应超过 512 KiB",
            ));
        }
    }
    let status = status as u16;
    let retry_after_ms = retry_after_from_req(req.0, status);
    Ok(Reply {
        status,
        body: out,
        retry_after_ms,
    })
}

/// 通用流式请求：响应体按 WinHTTP 读取块回调 `on_chunk`，返回 false 立即中止读取。
/// 保留已收集的字节并返回 Ok；累计响应体上限 4 MiB，超限返回错误且不回显请求头。
pub fn http_stream(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u32,
    on_chunk: &mut dyn FnMut(&[u8]) -> bool,
) -> io::Result<Reply> {
    const STREAM_MAX: usize = 4 * 1024 * 1024;
    let sent = send_request(method, url, headers, body, timeout_ms, 4096)?;
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let got = read_chunk(&sent.req, &mut buf)?;
        if got == 0 {
            break;
        }
        if out.len() + got > STREAM_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "平台流式响应超过 4 MiB",
            ));
        }
        out.extend_from_slice(&buf[..got]);
        if !on_chunk(&buf[..got]) {
            break;
        }
    }
    let retry_after_ms = retry_after_from_req(sent.req.0, sent.status);
    Ok(Reply {
        status: sent.status,
        body: out,
        retry_after_ms,
    })
}

/// 流式下载到文件：分块写入，超过 `max_bytes` 即中止并删除半成品文件。
/// 仅支持 GET/POST，支持较长查询串 URL；错误不回显地址、请求头或密钥。
pub fn download_to_file(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    dest: &Path,
    max_bytes: u64,
    timeout_ms: u32,
) -> io::Result<DownloadReply> {
    let result = download_inner(method, url, headers, dest, max_bytes, timeout_ms);
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn download_inner(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    dest: &Path,
    max_bytes: u64,
    timeout_ms: u32,
) -> io::Result<DownloadReply> {
    let sent = send_request(method, url, headers, None, timeout_ms, 4096)?;
    let mut file = File::create(dest)?;
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let got = read_chunk(&sent.req, &mut buf)?;
        if got == 0 {
            break;
        }
        let got = got as u64;
        if total.saturating_add(got) > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "平台下载超过大小上限",
            ));
        }
        file.write_all(&buf[..got as usize])?;
        total += got;
    }
    file.flush()?;
    Ok(DownloadReply {
        status: sent.status,
        bytes: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn header_end(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
    }

    fn read_request(stream: &mut TcpStream) -> Vec<u8> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(end) = header_end(&buf) {
                        let head = String::from_utf8_lossy(&buf[..end]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + len {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        buf
    }

    fn spawn_server(
        parts: Vec<(Vec<u8>, u64)>,
        request_sink: Option<Arc<Mutex<Vec<u8>>>>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let req = read_request(&mut stream);
                if let Some(sink) = request_sink {
                    *sink.lock().unwrap() = req;
                }
                for (bytes, delay) in parts {
                    if delay > 0 {
                        thread::sleep(Duration::from_millis(delay));
                    }
                    if stream.write_all(&bytes).is_err() {
                        break;
                    }
                    let _ = stream.flush();
                }
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn http_stream_reads_chunked_body() {
        let full = "data: one\n\ndata: two\n\n";
        let mut resp = Vec::new();
        resp.extend_from_slice(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        );
        resp.extend_from_slice(b"b\r\ndata: one\n\n\r\n");
        resp.extend_from_slice(b"b\r\ndata: two\n\n\r\n0\r\n\r\n");
        let base = spawn_server(vec![(resp, 0)], None);
        let mut calls = 0usize;
        let mut seen = Vec::new();
        let reply = http_stream(
            "GET",
            &format!("{base}/events"),
            &[("Accept", "text/event-stream")],
            None,
            5000,
            &mut |chunk| {
                calls += 1;
                seen.extend_from_slice(chunk);
                true
            },
        )
        .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, full.as_bytes());
        assert_eq!(seen, full.as_bytes());
        assert!(calls >= 1);
    }

    #[test]
    fn http_stream_stops_when_callback_returns_false() {
        let total = 24_000usize;
        let mut first = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        first.extend_from_slice(&vec![b'a'; 12_000]);
        let mut second = vec![b'b'; 12_000];
        second[100..103].copy_from_slice(b"two");
        let base = spawn_server(vec![(first, 0), (second, 400)], None);
        let mut calls = 0usize;
        let reply = http_stream(
            "GET",
            &format!("{base}/events"),
            &[],
            None,
            5000,
            &mut |_| {
                calls += 1;
                false
            },
        )
        .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(calls, 1);
        assert!(reply.body.len() <= 8192);
        assert!(!String::from_utf8_lossy(&reply.body).contains("two"));
    }

    #[test]
    fn http_stream_posts_body_and_reads_reply() {
        let sink = Arc::new(Mutex::new(Vec::new()));
        let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}".to_vec();
        let base = spawn_server(vec![(resp, 0)], Some(sink.clone()));
        let mut got = Vec::new();
        let reply = http_stream(
            "POST",
            &format!("{base}/api"),
            &[("Content-Type", "application/json")],
            Some(b"{\"a\":1}"),
            5000,
            &mut |chunk| {
                got.extend_from_slice(chunk);
                true
            },
        )
        .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"{\"ok\":true}");
        assert_eq!(got, b"{\"ok\":true}");
        let req = sink.lock().unwrap();
        let text = String::from_utf8_lossy(&req);
        assert!(text.starts_with("POST /api "));
        assert!(text.ends_with("{\"a\":1}"));
    }

    #[test]
    fn download_to_file_streams_binary_and_enforces_limit() {
        let payload: Vec<u8> = (0u8..=255).cycle().take(70_000).collect();
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        )
        .into_bytes();
        resp.extend_from_slice(&payload);
        let base = spawn_server(vec![(resp, 0)], None);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dest =
            std::env::temp_dir().join(format!("ccb-net-test-{}-{}.bin", std::process::id(), nanos));
        let reply = download_to_file(
            "GET",
            &format!("{base}/file.bin?x=1&y=2"),
            &[],
            &dest,
            1024 * 1024,
            5000,
        )
        .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.bytes, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        let _ = std::fs::remove_file(&dest);

        let mut big =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
        big.extend_from_slice(&[b'x'; 100]);
        let base2 = spawn_server(vec![(big, 0)], None);
        let dest2 = std::env::temp_dir().join(format!(
            "ccb-net-test-limit-{}-{}.bin",
            std::process::id(),
            nanos
        ));
        let err =
            download_to_file("GET", &format!("{base2}/big"), &[], &dest2, 16, 5000).unwrap_err();
        assert!(err.to_string().contains("上限"), "错误信息应说明超限");
        assert!(!dest2.exists());
    }

    #[test]
    fn invalid_header_error_does_not_echo_secret() {
        let err = http_stream(
            "POST",
            "http://127.0.0.1:9/x",
            &[("X-Secret", "super-secret-value\r\nInjected: 1")],
            None,
            1000,
            &mut |_| true,
        )
        .unwrap_err();
        assert!(err.to_string().contains("控制字符"));
        assert!(!err.to_string().contains("super-secret-value"));
    }
}
