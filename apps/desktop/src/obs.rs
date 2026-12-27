//! OBS Studio 录像底座（V-P0-10 / V-P0-11 垂直切片）。
//!
//! 仅使用标准库 + 现有依赖：SHA-1 / SHA-256 / Base64 / 最小 WebSocket 客户端
//! 全部在本文件内实现，不新增第三方 crate，不使用 unsafe；
//! 唯一例外：`shell_execute_open` 直接调用 ShellExecuteW（局部 `#[allow(unsafe_code)]`）。
//!
//! 边界（未完成项会在 `obs_status` 的 notes 与 UI 中明确标注，不伪造成功）：
//! - 官方 OBS 自动下载/校验/安装未实现；只提供官方页面入口（obsproject.com / GitHub obs-studio releases）。
//! - OBS 密码不落 DPAPI：沿用 OBS 自己保存的 WebSocket 密码（global.ini 或新版
//!   plugin_config/obs-websocket/config.json，OBS 本身明文存储）；本模块不打印密码、不把密码返回给前端。
//! - OBS 由中枢以独立进程启动；关闭主窗口只隐藏到托盘，不终止 OBS 录制。
//!   旧版 `--recorder` 录制窗口同样是独立进程，关闭/重启中控不终止其录制；「保存并关闭」仅在旧录制空闲时
//!   清理残留界面进程，处于 waiting/recording/finishing 时保留该进程并继续录像。
//! - OBS 启动后 WebSocket 握手完成不代表 OBS 已就绪（请求返回代码 207）：
//!   `GetVersion` 与连接后的初始关键请求按 300ms→1s 退避重试（总预算约 12 秒），非瞬时错误不重试。
//! - 录制输出使用 Advanced 模式 + hybrid_mp4（Segment 类 muxer 才支持 SplitRecordFile）；
//!   OBS 原生 RecSplit 仅设 1440 分钟兜底，正式分段由中枢定时调用 SplitRecordFile（obs-websocket 5.5+）驱动。

use super::R;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const OBS_EXE: &str = "obs64.exe";
const PROFILE_NAME: &str = "CCB-Record";
const SCENE_NAME: &str = "CCB-Record";
const SCENE_SOURCE: &str = "CCB 录制";
const DISPLAY_SOURCE: &str = "CCB 屏幕采集";
const CAMERA_SOURCE: &str = "CCB 摄像头";
const DOWNLOAD_URL: &str = "https://obsproject.com/download";
const RELEASES_URL: &str = "https://github.com/obsproject/obs-studio/releases";
const TEST_SECONDS: u64 = 5;
const DEFAULT_TEST_DIR: &str = "测试";
const NAMING_MAX_LABEL: usize = 48;
const MAX_DURATION_MIN: u32 = 4320;
const MAX_SEGMENT_MIN: u32 = 1440;
const REC_TRAY_ID: &str = "ccb-rec-tray";
/// 分段失败后的重试间隔：避免每个心跳都请求 OBS，同时允许恢复后尽快清除告警。
const SPLIT_RETRY_MS: u64 = 15_000;

// ---------------------------------------------------------------------------
// 一、纯 Rust 加密原语（WebSocket 握手 / OBS 鉴权用）
// ---------------------------------------------------------------------------

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, item) in w.iter_mut().take(16).enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *item = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut w = [0u32; 64];
    for chunk in msg.as_chunks::<64>().0 {
        for (i, item) in w.iter_mut().take(16).enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *item = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn nonce_bytes(n: usize) -> Vec<u8> {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let c = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!("{nanos}:{}:{c}", std::process::id());
    let mut out = Vec::with_capacity(n + 32);
    let mut block = sha256(seed.as_bytes()).to_vec();
    while out.len() < n {
        out.extend_from_slice(&block);
        block = sha256(&block).to_vec();
    }
    out.truncate(n);
    out
}

fn random_hex(n: usize) -> String {
    nonce_bytes(n)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn obs_auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let secret = base64_encode(&sha256(format!("{password}{salt}").as_bytes()));
    base64_encode(&sha256(format!("{secret}{challenge}").as_bytes()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// 二、最小 WebSocket 客户端（RFC 6455 文本帧 + ping/pong + close）
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum WsFailure {
    Timeout,
    Closed(String),
    Protocol(String),
}

impl WsFailure {
    fn text(self) -> String {
        match self {
            WsFailure::Timeout => "OBS WebSocket 响应超时".into(),
            WsFailure::Closed(m) => m,
            WsFailure::Protocol(m) => m,
        }
    }
}

struct WsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

struct WsFrame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

impl WsClient {
    fn connect(host: &str, port: u16, path: &str, timeout: Duration) -> R<Self> {
        let addr = format!("{host}:{port}");
        let sock: SocketAddr = format!("{host}:{port}")
            .parse()
            .map_err(|_| format!("OBS WebSocket 地址无效：{addr}"))?;
        let mut stream = TcpStream::connect_timeout(&sock, timeout)
            .map_err(|e| format!("无法连接 OBS WebSocket（{addr}）：{e}"))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let key = base64_encode(&nonce_bytes(16));
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| format!("OBS WebSocket 握手发送失败：{e}"))?;
        let mut header = Vec::new();
        let mut tmp = [0u8; 2048];
        loop {
            let n = stream
                .read(&mut tmp)
                .map_err(|e| format!("OBS WebSocket 握手读取失败：{e}"))?;
            if n == 0 {
                return Err("OBS WebSocket 握手时连接被关闭".into());
            }
            header.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_bytes(&header, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&header[..pos]).to_string();
                let rest = header[pos + 4..].to_vec();
                let first = head.lines().next().unwrap_or("");
                if !first.starts_with("HTTP/1.1 101") {
                    return Err(format!("OBS WebSocket 握手失败：{first}"));
                }
                let mut expected = String::from("258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
                expected = format!("{key}{expected}");
                let expected = base64_encode(&sha1(expected.as_bytes()));
                let accept = head.lines().skip(1).find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("sec-websocket-accept")
                        .then(|| value.trim().to_string())
                });
                if accept.as_deref() != Some(expected.as_str()) {
                    return Err("OBS WebSocket 握手校验失败（Sec-WebSocket-Accept 不匹配）".into());
                }
                return Ok(Self { stream, buf: rest });
            }
            if header.len() > 16384 {
                return Err("OBS WebSocket 握手响应过大".into());
            }
        }
    }

    fn set_timeout(&self, d: Duration) {
        let _ = self.stream.set_read_timeout(Some(d));
    }

    fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, WsFailure> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 8192];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err(WsFailure::Closed("OBS WebSocket 连接已断开".into())),
                Ok(k) => self.buf.extend_from_slice(&tmp[..k]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Err(WsFailure::Timeout);
                }
                Err(e) => {
                    return Err(WsFailure::Closed(format!("OBS WebSocket 读取失败：{e}")));
                }
            }
        }
        let out = self.buf[..n].to_vec();
        self.buf.drain(..n);
        Ok(out)
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsFailure> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));
        let mask = nonce_bytes(4);
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= 0xFFFF {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .and_then(|_| self.stream.flush())
            .map_err(|e| WsFailure::Closed(format!("OBS WebSocket 发送失败：{e}")))
    }

    fn send_pong(&mut self, payload: &[u8]) -> Result<(), WsFailure> {
        self.send_frame(0xA, payload)
    }

    fn read_frame(&mut self) -> Result<WsFrame, WsFailure> {
        let head = self.read_exact_bytes(2)?;
        let fin = head[0] & 0x80 != 0;
        let opcode = head[0] & 0x0F;
        let masked = head[1] & 0x80 != 0;
        let mut len = (head[1] & 0x7F) as u64;
        if len == 126 {
            let b = self.read_exact_bytes(2)?;
            len = u16::from_be_bytes([b[0], b[1]]) as u64;
        } else if len == 127 {
            let b = self.read_exact_bytes(8)?;
            let mut arr = [0u8; 8];
            arr.copy_from_slice(&b);
            len = u64::from_be_bytes(arr);
        }
        if len > 32 * 1024 * 1024 {
            return Err(WsFailure::Protocol("OBS WebSocket 帧过大".into()));
        }
        let mask = if masked {
            let b = self.read_exact_bytes(4)?;
            Some([b[0], b[1], b[2], b[3]])
        } else {
            None
        };
        let mut payload = self.read_exact_bytes(len as usize)?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        Ok(WsFrame {
            fin,
            opcode,
            payload,
        })
    }

    fn recv_text(&mut self) -> Result<String, WsFailure> {
        loop {
            let first = self.read_frame()?;
            match first.opcode {
                0x1 | 0x2 => {
                    let mut data = first.payload;
                    let mut fin = first.fin;
                    while !fin {
                        let next = self.read_frame()?;
                        match next.opcode {
                            0x0 => {
                                data.extend_from_slice(&next.payload);
                                fin = next.fin;
                            }
                            0x9 => self.send_pong(&next.payload)?,
                            0xA => {}
                            0x8 => {
                                return Err(WsFailure::Closed("OBS WebSocket 已关闭".into()));
                            }
                            _ => {
                                return Err(WsFailure::Protocol(
                                    "OBS WebSocket 分片消息异常".into(),
                                ));
                            }
                        }
                    }
                    return String::from_utf8(data)
                        .map_err(|_| WsFailure::Protocol("OBS WebSocket 消息编码错误".into()));
                }
                0x9 => self.send_pong(&first.payload)?,
                0xA => {}
                0x8 => {
                    let reason =
                        String::from_utf8_lossy(&first.payload[2.min(first.payload.len())..])
                            .to_string();
                    return Err(WsFailure::Closed(if reason.is_empty() {
                        "OBS WebSocket 已关闭".into()
                    } else {
                        format!("OBS WebSocket 已关闭：{reason}")
                    }));
                }
                _ => {}
            }
        }
    }

    fn send_text(&mut self, text: &str) -> Result<(), WsFailure> {
        self.send_frame(0x1, text.as_bytes())
    }
}

// ---------------------------------------------------------------------------
// 三、OBS WebSocket v5 客户端（Hello / Identify / Request / Event）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct RetryPolicy {
    initial_ms: u64,
    max_ms: u64,
    budget_ms: u64,
}

/// OBS 就绪等待：300ms 起始、倍增至 1s 封顶、总预算约 12 秒。
const READY_RETRY: RetryPolicy = RetryPolicy {
    initial_ms: 300,
    max_ms: 1000,
    budget_ms: 12_000,
};

/// 仅 207（OBS is not ready to perform the request）视为“尚未就绪”的瞬时错误。
fn is_not_ready_code(err: &str) -> bool {
    err.contains("代码 207")
}

/// 连接阶段可重试的瞬时错误：握手被关闭/超时/连接拒绝/响应无法解析或 207；鉴权与版本业务错误不重试。
fn is_transient_connect_error(err: &str) -> bool {
    if is_not_ready_code(err) {
        return true;
    }
    if err.contains("鉴权") || err.contains("密码") || err.contains("RPC 版本") {
        return false;
    }
    [
        "无法连接 OBS WebSocket",
        "握手时连接被关闭",
        "握手读取失败",
        "握手发送失败",
        "OBS WebSocket 响应超时",
        "OBS WebSocket 连接已断开",
        "OBS WebSocket 已关闭",
        "握手响应无法解析",
    ]
    .iter()
    .any(|needle| err.contains(needle))
}

struct ObsClient {
    ws: WsClient,
    next_id: u64,
    pending_events: Vec<Value>,
    obs_version: String,
    websocket_version: String,
    available_requests: Vec<String>,
    get_version_attempts: u32,
    last_request_attempts: u32,
}

impl ObsClient {
    #[cfg(test)]
    fn connect(port: u16, password: Option<&str>, timeout: Duration) -> R<Self> {
        Self::connect_with_policy(port, password, timeout, READY_RETRY)
    }

    fn connect_with_policy(
        port: u16,
        password: Option<&str>,
        timeout: Duration,
        retry: RetryPolicy,
    ) -> R<Self> {
        let mut ws = WsClient::connect("127.0.0.1", port, "/", timeout)?;
        ws.set_timeout(Duration::from_secs(5));
        let hello_text = ws.recv_text().map_err(WsFailure::text)?;
        let hello: Value = serde_json::from_str(&hello_text)
            .map_err(|e| format!("OBS WebSocket 握手响应无法解析：{e}"))?;
        if hello["op"].as_i64() != Some(0) {
            return Err("OBS WebSocket 未返回 Hello 消息".into());
        }
        let d = &hello["d"];
        if let Some(rpc) = d["rpcVersion"].as_i64()
            && rpc < 1
        {
            return Err(format!("OBS WebSocket RPC 版本过低（{rpc}），需要 v5"));
        }
        let mut payload = json!({"rpcVersion": 1});
        if let Some(auth) = d.get("authentication").filter(|v| v.is_object()) {
            let challenge = auth["challenge"]
                .as_str()
                .ok_or("OBS WebSocket 鉴权缺少 challenge")?;
            let salt = auth["salt"].as_str().ok_or("OBS WebSocket 鉴权缺少 salt")?;
            let pwd = password.ok_or("OBS 已启用 WebSocket 鉴权，但本机配置中没有密码")?;
            payload["authentication"] = json!(obs_auth_string(pwd, salt, challenge));
        }
        let identify = json!({"op": 1, "d": payload});
        ws.send_text(&identify.to_string())
            .map_err(WsFailure::text)?;
        let mut pending = Vec::new();
        loop {
            let text = ws.recv_text().map_err(WsFailure::text)?;
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| format!("OBS WebSocket 鉴权响应无法解析：{e}"))?;
            match v["op"].as_i64() {
                Some(2) => break,
                Some(5) => pending.push(v),
                Some(7) => continue,
                Some(0) | Some(1) => continue,
                _ => {
                    return Err(format!(
                        "OBS WebSocket 鉴权未通过（op={}），请检查 WebSocket 密码或确认 OBS 已启用 v5 WebSocket",
                        v["op"]
                    ));
                }
            }
        }
        ws.set_timeout(Duration::from_secs(8));
        let mut client = Self {
            ws,
            next_id: 1,
            pending_events: pending,
            obs_version: String::new(),
            websocket_version: String::new(),
            available_requests: Vec::new(),
            get_version_attempts: 0,
            last_request_attempts: 0,
        };
        let version = client.request_ready_with("GetVersion", json!({}), retry)?;
        client.get_version_attempts = client.last_request_attempts;
        client.obs_version = version["obsVersion"].as_str().unwrap_or("").to_string();
        client.websocket_version = version["obsWebSocketVersion"]
            .as_str()
            .unwrap_or("")
            .to_string();
        client.available_requests = version["availableRequests"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if !client.has_request("SetRecordDirectory") {
            return Err(format!(
                "当前 OBS WebSocket 版本（{}）不支持 SetRecordDirectory，请升级 OBS Studio 到 31 及以上（obs-websocket 5.5+）",
                if client.websocket_version.is_empty() {
                    "未知"
                } else {
                    &client.websocket_version
                }
            ));
        }
        Ok(client)
    }

    fn has_request(&self, name: &str) -> bool {
        self.available_requests.iter().any(|r| r == name)
    }

    fn request(&mut self, request_type: &str, data: Value) -> R<Value> {
        self.request_timeout(request_type, data, Duration::from_secs(8))
    }

    fn request_timeout(&mut self, request_type: &str, data: Value, timeout: Duration) -> R<Value> {
        let id = format!("ccb-{}", self.next_id);
        self.next_id += 1;
        let mut d = json!({"requestType": request_type, "requestId": id});
        if data.as_object().is_some_and(|o| !o.is_empty()) {
            d["requestData"] = data;
        }
        let req = json!({"op": 6, "d": d});
        self.ws.set_timeout(timeout);
        let send = self.ws.send_text(&req.to_string());
        let result = match send {
            Ok(()) => self.await_response(&id, request_type),
            Err(e) => Err(e.text()),
        };
        self.ws.set_timeout(Duration::from_secs(8));
        result
    }

    /// 启动阶段关键请求：仅对 207（OBS 尚未就绪）做有上限退避重试，其他错误原样返回。
    fn request_ready(&mut self, request_type: &str, data: Value) -> R<Value> {
        self.request_ready_with(request_type, data, READY_RETRY)
    }

    fn request_ready_with(
        &mut self,
        request_type: &str,
        data: Value,
        policy: RetryPolicy,
    ) -> R<Value> {
        let started = Instant::now();
        let budget = Duration::from_millis(policy.budget_ms);
        let mut delay = policy.initial_ms.max(1);
        let mut attempts: u32 = 0;
        let result = loop {
            attempts += 1;
            match self.request(request_type, data.clone()) {
                Ok(v) => break Ok(v),
                Err(e) => {
                    if !is_not_ready_code(&e) {
                        break Err(e);
                    }
                    let elapsed = started.elapsed();
                    if elapsed >= budget {
                        break Err(format!(
                            "{e}（已尝试 {attempts} 次，共等待 {} ms，OBS 仍未就绪）",
                            elapsed.as_millis()
                        ));
                    }
                    let wait = (budget - elapsed).min(Duration::from_millis(delay));
                    thread::sleep(wait);
                    delay = (delay.saturating_mul(2)).min(policy.max_ms);
                }
            }
        };
        self.last_request_attempts = attempts;
        result
    }

    fn await_response(&mut self, id: &str, request_type: &str) -> R<Value> {
        loop {
            let text = self.ws.recv_text().map_err(WsFailure::text)?;
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| format!("OBS WebSocket 响应无法解析：{e}"))?;
            match v["op"].as_i64() {
                Some(7) => {
                    if v["d"]["requestId"].as_str() != Some(id) {
                        continue;
                    }
                    let status = &v["d"]["requestStatus"];
                    if status["result"].as_bool() == Some(true) {
                        return Ok(v["d"].get("responseData").cloned().unwrap_or(Value::Null));
                    }
                    let code = status["code"].as_i64().unwrap_or(0);
                    let comment = status["comment"].as_str().unwrap_or("");
                    if code == 204 {
                        return Err(format!(
                            "当前 OBS 不支持请求 {request_type}（需要 obs-websocket 5.5+，请升级 OBS Studio）"
                        ));
                    }
                    let hint = match code {
                        600 => "请求字段无效",
                        601 => "请求参数无效",
                        602 => "OBS 中不存在对应资源",
                        603 => "OBS 中已存在同名资源",
                        604 => "OBS 资源类型不匹配",
                        _ => "OBS 拒绝了请求",
                    };
                    return Err(format!(
                        "{hint}：{request_type} 失败（代码 {code}）{}",
                        if comment.is_empty() {
                            String::new()
                        } else {
                            format!("：{comment}")
                        }
                    ));
                }
                Some(5) => self.pending_events.push(v),
                Some(0) | Some(1) | Some(2) | Some(8) | Some(9) => {}
                _ => {}
            }
        }
    }

    fn take_event(&mut self, event_type: &str) -> Option<Value> {
        self.pending_events
            .iter()
            .position(|e| e["d"]["eventType"].as_str() == Some(event_type))
            .map(|idx| self.pending_events.remove(idx))
    }

    fn wait_event(&mut self, event_type: &str, timeout: Duration) -> Option<Value> {
        if let Some(ev) = self.take_event(event_type) {
            return Some(ev);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            self.ws.set_timeout(left.min(Duration::from_millis(400)));
            match self.ws.recv_text() {
                Ok(text) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&text)
                        && v["op"].as_i64() == Some(5)
                    {
                        if v["d"]["eventType"].as_str() == Some(event_type) {
                            self.ws.set_timeout(Duration::from_secs(8));
                            return Some(v);
                        }
                        self.pending_events.push(v);
                    }
                }
                Err(WsFailure::Timeout) => continue,
                Err(_) => {
                    self.ws.set_timeout(Duration::from_secs(8));
                    return None;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 四、本地时间与命名规则（§4.9.4）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WallTime {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

/// Howard Hinnant 的 civil_from_days：把 Unix 纪元天数换成公历日期（纯函数，无 unsafe）。
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m, d)
}

fn wall_from_ms(ms: i64, offset_min: i64) -> WallTime {
    let total_sec = ms.div_euclid(1000) + offset_min * 60;
    let days = total_sec.div_euclid(86_400);
    let sec_of_day = total_sec.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    WallTime {
        year,
        month,
        day,
        hour: sec_of_day / 3600,
        minute: (sec_of_day % 3600) / 60,
        second: sec_of_day % 60,
    }
}

fn local_offset_minutes() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[int]([TimeZoneInfo]::Local.GetUtcOffset([DateTimeOffset]::Now).TotalMinutes)",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .parse::<i64>()
                    .ok()
            })
            .filter(|v| (-18 * 60..=18 * 60).contains(v))
            .unwrap_or(0)
    })
}

fn local_wall_time(ms: u64) -> WallTime {
    wall_from_ms(ms as i64, local_offset_minutes())
}

fn is_allowed_label_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '_'
        || c == '-'
        || matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// 字样清洗：只允许中英文、数字、`_`、`-`；其余（含 `\ / : * ? " < > |` 与空白）直接删除；最长 48 字符。
fn sanitize_label(raw: &str) -> String {
    raw.chars()
        .filter(|c| is_allowed_label_char(*c))
        .take(NAMING_MAX_LABEL)
        .collect()
}

/// 空字样回退赛事名；赛事名也为空时回退「未命名赛事」（此时禁止正式开始录制）。
fn resolve_label(requested: &str, contest_name: &str) -> String {
    let own = sanitize_label(requested);
    if !own.is_empty() {
        return own;
    }
    let contest = sanitize_label(contest_name);
    if !contest.is_empty() {
        return contest;
    }
    "未命名赛事".into()
}

/// 正式录制/测试前的字样校验：必须有可用的赛事名或自定义字样，否则拒绝开始。
fn validate_label(requested: &str, contest_name: &str) -> R<String> {
    let own = sanitize_label(requested);
    if !own.is_empty() {
        return Ok(own);
    }
    let contest = sanitize_label(contest_name);
    if !contest.is_empty() {
        return Ok(contest);
    }
    Err("未填写赛事名称，无法开始录像".into())
}

/// 目录名清洗：只保留中英文、数字、`_`、`-`；其他字符替换为 `_`；去掉首尾点/空格；避开 Windows 保留名。
fn safe_path_component(raw: &str) -> String {
    let filtered: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric()
                || c == '_'
                || c == '-'
                || matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
            {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut name: String = filtered.trim_matches(|c| c == '.' || c == ' ').to_string();
    while name.contains("__") {
        name = name.replace("__", "_");
    }
    if name.is_empty() || name == "." || name == ".." {
        name = "未命名赛事".into();
    }
    let upper = name.to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved.contains(&upper.as_str()) {
        name = format!("_{name}");
    }
    name.chars().take(64).collect()
}

/// 本场录像目录：`<默认录像根目录>\<赛事编号>\`。
fn session_dir_for(root: &Path, contest_id: &str) -> PathBuf {
    let id = if contest_id.trim().is_empty() {
        "未指定赛事".to_string()
    } else {
        safe_path_component(contest_id)
    };
    root.join(id)
}

fn time_token(t: &WallTime, same_minute: bool) -> String {
    if same_minute {
        format!("{}.{:02}.{:02}", t.hour, t.minute, t.second)
    } else if t.minute == 0 {
        format!("{}", t.hour)
    } else {
        format!("{}.{:02}", t.hour, t.minute)
    }
}

/// 统一命名：`{开始时间}-{结束时间}_{字样}[_测试].mp4`。
/// - 小时不补零；分钟在出现时补两位（`9.47` / `9.30` / `10.15`）；整点只写小时（`9` / `10`）。
/// - 同一分钟内起止用 `H.MM.SS`（`9.00.05-9.00.25`）。
/// - 跨午夜（开始与结束不在同一天）时两端加 `MMDD.` 前缀（`1226.23.30-1227.0.30`）。
fn format_recording_name(start: &WallTime, end: &WallTime, label: &str, test: bool) -> String {
    let same_day = (start.year, start.month, start.day) == (end.year, end.month, end.day);
    let same_minute = same_day && start.hour == end.hour && start.minute == end.minute;
    let (p_start, p_end) = if same_day {
        (String::new(), String::new())
    } else {
        (
            format!("{:02}{:02}.", start.month, start.day),
            format!("{:02}{:02}.", end.month, end.day),
        )
    };
    let start_token = format!("{p_start}{}", time_token(start, same_minute));
    let end_token = format!("{p_end}{}", time_token(end, same_minute));
    let suffix = if test { "_测试" } else { "" };
    format!("{start_token}-{end_token}_{label}{suffix}.mp4")
}

fn dir_lower_names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// 不覆盖：目标名已存在时依序追加 `_2`、`_3`；按小写比较（文件系统不区分大小写）。
fn unique_name_with(existing: &BTreeSet<String>, stem: &str, ext: &str) -> String {
    let first = format!("{stem}.{ext}");
    if !existing.contains(&first.to_lowercase()) {
        return first;
    }
    for n in 2..=9999u32 {
        let name = format!("{stem}_{n}.{ext}");
        if !existing.contains(&name.to_lowercase()) {
            return name;
        }
    }
    format!("{stem}_{}.{ext}", now_ms())
}

fn unique_file_name(dir: &Path, stem: &str) -> String {
    unique_name_with(&dir_lower_names(dir), stem, "mp4")
}

// ---------------------------------------------------------------------------
// 五、每场录制配置 recording-obs.json
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct ObsConfig {
    contest_id: String,
    contest_name: String,
    label: String,
    label_custom: bool,
    duration_min: u32,
    segment_min: u32,
    monitor_id: String,
    camera_id: String,
    camera_name: String,
    updated_ms: u64,
}

impl ObsConfig {
    fn defaults(contest_id: &str, contest_name: &str) -> Self {
        Self {
            contest_id: contest_id.to_string(),
            contest_name: contest_name.to_string(),
            label: resolve_label("", contest_name),
            label_custom: false,
            duration_min: 60,
            segment_min: 60,
            monitor_id: String::new(),
            camera_id: String::new(),
            camera_name: String::new(),
            updated_ms: now_ms(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "schema": "ccb-recording-obs/1",
            "contest_id": self.contest_id,
            "contest_name": self.contest_name,
            "label": self.label,
            "label_custom": self.label_custom,
            "duration_min": self.duration_min,
            "segment_min": self.segment_min,
            "monitor_id": self.monitor_id,
            "camera_id": self.camera_id,
            "camera_name": self.camera_name,
            "updated_ms": self.updated_ms,
        })
    }
}

fn u32_field(v: &Value, key: &str, default: u32, min: u32, max: u32, msg: &str) -> R<u32> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(n)) => {
            let n = n.as_i64().ok_or_else(|| msg.to_string())?;
            if n < min as i64 || n > max as i64 {
                Err(msg.to_string())
            } else {
                Ok(n as u32)
            }
        }
        Some(_) => Err(msg.to_string()),
    }
}

const DURATION_MSG: &str = "总时长必须在 1 到 4320 分钟之间（1 分钟–72 小时）";
const SEGMENT_MSG: &str = "分段间隔必须在 1 到 1440 分钟之间";

/// 校验并规范化配置输入；既用于保存/开始前校验，也用于读取已有 recording-obs.json。
fn parse_config_value(v: &Value, contest_id: &str, contest_name: &str) -> R<ObsConfig> {
    let stored_contest = v["contest_name"].as_str().unwrap_or("");
    let effective_contest = if contest_name.trim().is_empty() {
        stored_contest.to_string()
    } else {
        contest_name.to_string()
    };
    let effective_id = if contest_id.trim().is_empty() {
        v["contest_id"].as_str().unwrap_or("").to_string()
    } else {
        contest_id.to_string()
    };
    let contest_clean = sanitize_label(&effective_contest);
    let raw_label = v["label"].as_str().unwrap_or("");
    let label_clean = sanitize_label(raw_label);
    let label_custom = match v["label_custom"].as_bool() {
        Some(flag) => flag && !label_clean.is_empty(),
        None => !label_clean.is_empty() && label_clean != contest_clean,
    };
    let label = if label_custom {
        label_clean.clone()
    } else if !contest_clean.is_empty() {
        // 未手改字样时跟随当前赛事名（改赛事名后自动跟随）
        contest_clean.clone()
    } else if !label_clean.is_empty() {
        label_clean
    } else {
        "未命名赛事".into()
    };
    let duration_min = u32_field(v, "duration_min", 60, 1, MAX_DURATION_MIN, DURATION_MSG)?;
    let segment_min = u32_field(v, "segment_min", 60, 1, MAX_SEGMENT_MIN, SEGMENT_MSG)?;
    let monitor_id = v["monitor_id"].as_str().unwrap_or("").to_string();
    let camera_id = v["camera_id"].as_str().unwrap_or("").to_string();
    let camera_name = v["camera_name"].as_str().unwrap_or("").to_string();
    Ok(ObsConfig {
        contest_id: effective_id,
        contest_name: effective_contest,
        label,
        label_custom,
        duration_min,
        segment_min,
        monitor_id,
        camera_id,
        camera_name,
        updated_ms: now_ms(),
    })
}

fn config_file_in(dir: &Path) -> PathBuf {
    dir.join("recording-obs.json")
}

fn write_json_atomic(path: &Path, value: &Value) -> R<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建目录 {}：{e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存 {} 失败：{e}", path.display())
    })
}

fn read_json_limited(path: &Path, limit: u64) -> R<Value> {
    let meta = fs::metadata(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if meta.len() > limit {
        return Err(format!("{} 过大（{} 字节）", path.display(), meta.len()));
    }
    let data = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    serde_json::from_slice(&data).map_err(|e| format!("{} 不是有效 JSON：{e}", path.display()))
}

fn write_config(contest_dir: &Path, cfg: &ObsConfig) -> R<PathBuf> {
    fs::create_dir_all(contest_dir)
        .map_err(|e| format!("无法创建本场目录 {}：{e}", contest_dir.display()))?;
    let path = config_file_in(contest_dir);
    write_json_atomic(&path, &cfg.to_json())?;
    Ok(path)
}

/// 读取本场目录的 recording-obs.json；不存在返回 None；损坏返回中文错误。
fn read_config_file(contest_dir: &Path, contest_name: &str) -> R<Option<ObsConfig>> {
    let path = config_file_in(contest_dir);
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let v = read_json_limited(&path, 256 * 1024)?;
    let cfg = parse_config_value(&v, "", contest_name)?;
    Ok(Some(cfg))
}

// ---------------------------------------------------------------------------
// 六、OBS 检测与设备枚举
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ObsInstall {
    installed: bool,
    path: Option<PathBuf>,
    version: Option<String>,
    source: String,
    error: Option<String>,
}

fn tools_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|v| PathBuf::from(v).join("CCB-ZC").join("tools"))
}

fn appdata_obs_dir() -> R<PathBuf> {
    let appdata =
        std::env::var_os("APPDATA").ok_or("缺少 APPDATA 环境变量，无法定位 OBS 配置目录")?;
    Ok(PathBuf::from(appdata).join("obs-studio"))
}

fn reg_default_value(key: &str) -> Option<String> {
    let out = Command::new("reg")
        .args(["query", key, "/ve"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pos) = line.find("REG_SZ") {
            let v = line[pos + "REG_SZ".len()..].trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn reg_value(key: &str, value: &str) -> Option<String> {
    let out = Command::new("reg")
        .args(["query", key, "/v", value])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pos) = line.find("REG_SZ") {
            let v = line[pos + "REG_SZ".len()..].trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// 安装版 OBS 的版本号在卸载注册表项里（DisplayVersion），查询比 PowerShell 读 exe 版本资源快得多。
fn uninstall_version() -> Option<String> {
    for key in [
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OBS Studio",
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\OBS Studio",
        r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OBS Studio",
    ] {
        if let Some(v) = reg_value(key, "DisplayVersion") {
            return Some(v);
        }
    }
    None
}

/// 检测顺序：中枢工具目录（便携 OBS）→ 注册表 → Program Files / LocalAppData 常见路径。
fn obs_candidates() -> Vec<(PathBuf, &'static str)> {
    let mut list: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(tools) = tools_root() {
        list.push((
            tools
                .join("obs-studio")
                .join("bin")
                .join("64bit")
                .join(OBS_EXE),
            "tools",
        ));
        list.push((
            tools.join("obs").join("bin").join("64bit").join(OBS_EXE),
            "tools",
        ));
        if let Ok(rd) = fs::read_dir(&tools) {
            for entry in rd.filter_map(|e| e.ok()) {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let lower = entry.file_name().to_string_lossy().to_lowercase();
                if !lower.starts_with("obs") {
                    continue;
                }
                list.push((dir.join("bin").join("64bit").join(OBS_EXE), "tools"));
                if let Ok(inner) = fs::read_dir(&dir) {
                    for child in inner.filter_map(|e| e.ok()) {
                        if child.path().is_dir() {
                            list.push((
                                child.path().join("bin").join("64bit").join(OBS_EXE),
                                "tools",
                            ));
                        }
                    }
                }
            }
        }
    }
    for key in [
        r"HKLM\SOFTWARE\OBS Studio",
        r"HKLM\SOFTWARE\WOW6432Node\OBS Studio",
        r"HKCU\SOFTWARE\OBS Studio",
    ] {
        if let Some(dir) = reg_default_value(key) {
            let p = PathBuf::from(dir);
            list.push((p.join("bin").join("64bit").join(OBS_EXE), "registry"));
        }
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(var) {
            list.push((
                PathBuf::from(base)
                    .join("obs-studio")
                    .join("bin")
                    .join("64bit")
                    .join(OBS_EXE),
                "program_files",
            ));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        list.push((
            base.join("Programs")
                .join("obs-studio")
                .join("bin")
                .join("64bit")
                .join(OBS_EXE),
            "local_app_data",
        ));
        list.push((
            base.join("obs-studio")
                .join("bin")
                .join("64bit")
                .join(OBS_EXE),
            "local_app_data",
        ));
    }
    list
}

fn exe_version(path: &Path) -> Option<String> {
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!("(Get-Item -LiteralPath '{escaped}').VersionInfo.ProductVersion");
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let v = v.lines().last().unwrap_or("").trim().to_string();
    (!v.is_empty()).then_some(v)
}

fn version_major(version: &str) -> Option<u32> {
    version
        .trim()
        .trim_start_matches('v')
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|s| s.parse::<u32>().ok())
}

fn detect_install(override_path: Option<&Path>) -> ObsInstall {
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(p) = override_path {
        candidates.push((p.to_path_buf(), "override"));
    }
    if let Some(env_path) = std::env::var_os("CCB_OBS_PATH") {
        candidates.push((PathBuf::from(env_path), "env"));
    }
    candidates.extend(obs_candidates());
    let mut seen = BTreeSet::new();
    for (path, source) in candidates {
        let key = path.to_string_lossy().to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if path.is_file() {
            let version = if source == "registry" || source == "program_files" {
                uninstall_version().or_else(|| exe_version(&path))
            } else {
                exe_version(&path)
            };
            return ObsInstall {
                installed: true,
                path: Some(path),
                version,
                source: source.to_string(),
                error: None,
            };
        }
    }
    ObsInstall {
        installed: false,
        path: None,
        version: None,
        source: "none".into(),
        error: None,
    }
}

fn obs_running() -> bool {
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq obs64.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("obs64.exe")
        })
        .unwrap_or(false)
}

#[derive(Clone, Debug)]
struct MonitorInfo {
    id: String,
    name: String,
    label: String,
    device_name: String,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    primary: bool,
    index: u32,
}

impl MonitorInfo {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "label": self.label,
            "device_name": self.device_name,
            "width": self.width,
            "height": self.height,
            "x": self.x,
            "y": self.y,
            "primary": self.primary,
            "index": self.index,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CameraInfo {
    id: String,
    name: String,
    built_in: bool,
}

impl CameraInfo {
    fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "built_in": self.built_in})
    }
}

fn enumerate_monitors(app: &AppHandle) -> R<Vec<MonitorInfo>> {
    let monitors = app
        .available_monitors()
        .map_err(|e| format!("无法枚举显示器：{e}"))?;
    if monitors.is_empty() {
        return Err("未检测到可用显示器".into());
    }
    let primary = app.primary_monitor().ok().flatten();
    let total = monitors.len();
    let mut out = Vec::with_capacity(total);
    let mut secondary_used = false;
    for (idx, m) in monitors.iter().enumerate() {
        let size = m.size();
        let pos = m.position();
        let device_name = m
            .name()
            .cloned()
            .unwrap_or_else(|| format!("DISPLAY{}", idx + 1));
        let is_primary = match &primary {
            Some(p) => p.position() == m.position() && p.size() == m.size(),
            None => pos.x == 0 && pos.y == 0,
        };
        let label = if total == 1 || is_primary {
            format!("主屏（{}×{}）", size.width, size.height)
        } else if !secondary_used {
            secondary_used = true;
            format!("副屏（{}×{}）", size.width, size.height)
        } else {
            format!("显示器 {}（{}×{}）", idx + 1, size.width, size.height)
        };
        out.push(MonitorInfo {
            id: format!("monitor-{idx}"),
            name: if is_primary {
                "主屏".into()
            } else if label.starts_with("副屏") {
                "副屏".into()
            } else {
                format!("显示器 {}", idx + 1)
            },
            label,
            device_name,
            width: size.width,
            height: size.height,
            x: pos.x,
            y: pos.y,
            primary: is_primary,
            index: idx as u32,
        });
    }
    Ok(out)
}

// 注意：不要在这里加 `[Console]::OutputEncoding=[Text.Encoding]::UTF8`——本机实测会让每次
// PowerShell 启动从 ~1.4s 变成 ~13s。改为在 PowerShell 内把 UTF-8 JSON 转成 ASCII 的 Base64 输出，
// 既避免控制台代码页把中文设备名弄乱，也保持速度。
const CAMERA_SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; $json = Get-CimInstance Win32_PnPEntity | Where-Object { $_.PNPClass -eq 'Camera' -or $_.PNPClass -eq 'Image' } | Select-Object Name,PNPDeviceID,Status,PNPClass | ConvertTo-Json -Compress; if ($null -ne $json) { [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json)) }";

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn enumerate_cameras() -> R<Vec<CameraInfo>> {
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", CAMERA_SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("无法调用系统设备查询枚举摄像头：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "枚举摄像头失败：{}",
            if err.is_empty() {
                "PowerShell 查询未成功"
            } else {
                &err
            }
        ));
    }
    let encoded = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if encoded.is_empty() {
        return Ok(Vec::new());
    }
    let decoded = base64_decode(&encoded).ok_or("无法解析摄像头枚举结果：Base64 解码失败")?;
    let text = String::from_utf8_lossy(&decoded).trim().to_string();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let v: Value =
        serde_json::from_str(&text).map_err(|e| format!("无法解析摄像头枚举结果：{e}"))?;
    let rows: Vec<Value> = match v {
        Value::Array(a) => a,
        Value::Object(_) => vec![v],
        _ => Vec::new(),
    };
    let mut seen = BTreeSet::new();
    let mut cameras = Vec::new();
    for row in rows {
        let id = row["PNPDeviceID"].as_str().unwrap_or("").trim().to_string();
        let name = row["Name"].as_str().unwrap_or("").trim().to_string();
        let class = row["PNPClass"].as_str().unwrap_or("");
        let status = row["Status"].as_str().unwrap_or("");
        if id.is_empty() || name.is_empty() {
            continue;
        }
        if !status.is_empty() && !status.eq_ignore_ascii_case("OK") {
            continue;
        }
        let lower = name.to_lowercase();
        if class.eq_ignore_ascii_case("Image") && !lower.contains("cam") {
            continue;
        }
        if !seen.insert(id.to_lowercase()) {
            continue;
        }
        let built_in = [
            "integrated",
            "internal",
            "built-in",
            "内置",
            "内建",
            "facetime",
        ]
        .iter()
        .any(|k| lower.contains(k));
        cameras.push(CameraInfo { id, name, built_in });
    }
    cameras.sort_by(|a, b| b.built_in.cmp(&a.built_in).then(a.name.cmp(&b.name)));
    Ok(cameras)
}

// ---------------------------------------------------------------------------
// 七、OBS 专属 Profile / 场景集合 / WebSocket 配置（不覆盖用户原有配置）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct WsSettings {
    enabled: bool,
    port: Option<u16>,
    auth_required: bool,
    password: Option<String>,
}

impl WsSettings {
    fn usable(&self) -> bool {
        self.enabled && self.port.is_some() && (!self.auth_required || self.password.is_some())
    }
}

fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut in_section = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_section = t[1..t.len() - 1].trim().eq_ignore_ascii_case(section);
            continue;
        }
        if in_section
            && !t.is_empty()
            && !t.starts_with(';')
            && !t.starts_with('#')
            && let Some((k, v)) = t.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn ini_set(text: &str, section: &str, updates: &[(&str, String)]) -> String {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut start: Option<usize> = None;
    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if start.is_some() {
                end = i;
                break;
            }
            if t[1..t.len() - 1].trim().eq_ignore_ascii_case(section) {
                start = Some(i);
            }
        }
    }
    match start {
        Some(s) => {
            let mut remaining: Vec<(&str, String)> = updates.to_vec();
            for line in lines.iter_mut().take(end).skip(s + 1) {
                let t = line.trim().to_string();
                let Some((k, _)) = t.split_once('=') else {
                    continue;
                };
                let key = k.trim();
                if let Some(pos) = remaining
                    .iter()
                    .position(|(name, _)| name.eq_ignore_ascii_case(key))
                {
                    let (name, value) = remaining.remove(pos);
                    *line = format!("{name}={value}");
                }
            }
            for (insert_at, (name, value)) in (end..).zip(remaining) {
                lines.insert(insert_at, format!("{name}={value}"));
            }
        }
        None => {
            if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            for (name, value) in updates {
                lines.push(format!("{name}={value}"));
            }
        }
    }
    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn ws_config_path(obs_root: &Path) -> PathBuf {
    obs_root
        .join("plugin_config")
        .join("obs-websocket")
        .join("config.json")
}

fn ws_from_json(v: &Value) -> WsSettings {
    let enabled = v["server_enabled"].as_bool().unwrap_or(false);
    let port = v["server_port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0);
    let auth_required = v["auth_required"].as_bool().unwrap_or(true);
    let password = v["server_password"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    WsSettings {
        enabled,
        port,
        auth_required,
        password,
    }
}

fn read_ws_settings(obs_root: &Path) -> WsSettings {
    // OBS 31+（obs-websocket 5.5+）把 WebSocket 配置迁到 plugin_config/obs-websocket/config.json，
    // 旧版仍在 global.ini 的 [OBSWebSocket] 段；优先读新文件，读不到再退回旧格式。
    let json_path = ws_config_path(obs_root);
    if let Ok(text) = fs::read_to_string(&json_path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && v.is_object()
    {
        return ws_from_json(&v);
    }
    let text = fs::read_to_string(obs_root.join("global.ini")).unwrap_or_default();
    let enabled = ini_get(&text, "OBSWebSocket", "ServerEnabled")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let port = ini_get(&text, "OBSWebSocket", "ServerPort")
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p > 0);
    let auth_required = ini_get(&text, "OBSWebSocket", "AuthRequired")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(true);
    let password = ini_get(&text, "OBSWebSocket", "ServerPassword").filter(|v| !v.is_empty());
    WsSettings {
        enabled,
        port,
        auth_required,
        password,
    }
}

fn pick_free_port() -> R<u16> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("无法分配本机回环端口：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("无法读取本机端口：{e}"))?
        .port();
    drop(listener);
    Ok(port)
}

#[derive(Debug)]
struct WsEnsure {
    settings: WsSettings,
    changed: bool,
    backup: Option<String>,
}

/// 已有可用 WebSocket 配置直接复用；未启用时先备份再写随机端口 + 随机密码。
/// 同时写新版 `plugin_config/obs-websocket/config.json`（OBS 31+ / obs-websocket 5.5+）和旧版
/// `global.ini` 的 `[OBSWebSocket]` 段（OBS 28–30），两边值一致，兼容新旧 OBS，不触碰其它配置。
fn ensure_ws_settings(obs_root: &Path, obs_is_running: bool) -> R<WsEnsure> {
    let existing = read_ws_settings(obs_root);
    if existing.usable() {
        return Ok(WsEnsure {
            settings: existing,
            changed: false,
            backup: None,
        });
    }
    if obs_is_running {
        return Err(
            "OBS 正在运行但尚未启用本机 WebSocket：为避免重启你正在使用的 OBS，请先退出 OBS 后重试，由中枢用专属配置 CCB-Record 重新启动"
                .into(),
        );
    }
    fs::create_dir_all(obs_root).map_err(|e| format!("无法创建 OBS 配置目录：{e}"))?;
    let port = existing.port.unwrap_or(pick_free_port()?);
    let password = existing
        .password
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| random_hex(16));
    let stamp = now_ms();
    let mut backup: Option<String> = None;

    // 新格式：plugin_config/obs-websocket/config.json（OBS 会把旧 global.ini 段迁移到这里）
    let json_path = ws_config_path(obs_root);
    let mut json_obj = fs::read_to_string(&json_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    if let Some(dir) = json_path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("无法创建 OBS WebSocket 配置目录：{e}"))?;
    }
    if json_path.exists() {
        let bak = json_path.with_file_name(format!("config.json.ccb-backup-{stamp}"));
        fs::copy(&json_path, &bak).map_err(|e| format!("备份 OBS WebSocket 配置失败：{e}"))?;
        if backup.is_none() {
            backup = Some(bak.to_string_lossy().to_string());
        }
    }
    if let Some(obj) = json_obj.as_object_mut() {
        obj.insert("server_enabled".into(), json!(true));
        obj.insert("server_port".into(), json!(port));
        obj.insert("auth_required".into(), json!(true));
        obj.insert("server_password".into(), json!(password.clone()));
        if !obj.contains_key("alerts_enabled") {
            obj.insert("alerts_enabled".into(), json!(false));
        }
    }
    let tmp_json = json_path.with_file_name(format!("config.json.ccb-tmp-{}", std::process::id()));
    fs::write(
        &tmp_json,
        serde_json::to_vec_pretty(&json_obj).unwrap_or_default(),
    )
    .map_err(|e| format!("写入 OBS WebSocket 配置失败：{e}"))?;
    fs::rename(&tmp_json, &json_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_json);
        format!("保存 OBS WebSocket 配置失败：{e}")
    })?;

    // 旧格式：global.ini 的 [OBSWebSocket] 段（只改这一段，其它键原样保留）
    let ini_path = obs_root.join("global.ini");
    let mut text = fs::read_to_string(&ini_path).unwrap_or_default();
    if ini_path.exists() {
        let bak = obs_root.join(format!("global.ini.ccb-backup-{stamp}"));
        fs::copy(&ini_path, &bak).map_err(|e| format!("备份 OBS 配置失败：{e}"))?;
        if backup.is_none() {
            backup = Some(bak.to_string_lossy().to_string());
        }
    }
    let updates = vec![
        ("ServerEnabled", "true".to_string()),
        ("ServerPort", port.to_string()),
        ("AuthRequired", "true".to_string()),
        ("ServerPassword", password.clone()),
        ("AlertsEnabled", "false".to_string()),
    ];
    text = ini_set(&text, "OBSWebSocket", &updates);
    let tmp = obs_root.join(format!("global.ini.ccb-tmp-{}", std::process::id()));
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写入 OBS WebSocket 配置失败：{e}"))?;
    fs::rename(&tmp, &ini_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存 OBS WebSocket 配置失败：{e}")
    })?;
    Ok(WsEnsure {
        settings: WsSettings {
            enabled: true,
            port: Some(port),
            auth_required: true,
            password: Some(password),
        },
        changed: true,
        backup,
    })
}

fn pseudo_uuid(seed: &str) -> String {
    let h = sha256(seed.as_bytes());
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-4{}-8{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

#[derive(Clone, Debug)]
struct ProfilePlan {
    profile_name: String,
    scene_name: String,
    scene_source: String,
    display_source: String,
    camera_source: String,
    canvas_width: u32,
    canvas_height: u32,
    monitor_index: u32,
    camera_device_id: String,
    save_dir: PathBuf,
    fps: u32,
}

impl ProfilePlan {
    fn new(monitor: &MonitorInfo, camera: &CameraInfo, save_dir: &Path) -> Self {
        Self {
            profile_name: PROFILE_NAME.into(),
            scene_name: SCENE_NAME.into(),
            scene_source: SCENE_SOURCE.into(),
            display_source: DISPLAY_SOURCE.into(),
            camera_source: CAMERA_SOURCE.into(),
            canvas_width: monitor.width.max(320),
            canvas_height: monitor.height.max(180),
            monitor_index: monitor.index,
            camera_device_id: dshow_device_id(camera),
            save_dir: save_dir.to_path_buf(),
            fps: 30,
        }
    }
}

/// INI 值里的 Windows 路径必须把反斜杠写成双反斜杠：单反斜杠会被 OBS 当作转义，实测报 bad output path。
fn ini_escape_path(path: &str) -> String {
    path.replace('\\', "\\\\")
}

/// 录制 Profile（OBS 33 实测）：
/// - 必须 `Mode=Advanced`：Simple 输出不支持 `SplitRecordFile`；Advanced + `hybrid_mp4` 实测可分段。
/// - `RecSplitFile=true`/`RecSplitFileTime=1440`/`RecSplitFileSize=4096` 仅为兜底（24 小时/4 GiB），
///   避免与中枢按分段间隔主动调用的 `SplitRecordFile` 重复自动切段。
/// - `RecTracks=1` 保留一条静音 AAC 轨（实测 OBS 32 设 0 会让 StartRecord 卡住）；场景不含麦克风/桌面音频源。
/// - `RecFilePath` 指向本场目录，反斜杠双写。
fn build_profile_ini(plan: &ProfilePlan) -> String {
    format!(
        "[General]\nName={}\n\n[Video]\nBaseCX={}\nBaseCY={}\nOutputCX={}\nOutputCY={}\nFPSType=0\nFPSCommon={}\n\n[Output]\nMode=Advanced\n\n[AdvOut]\nRecType=Standard\nRecFilePath={}\nRecFormat2=hybrid_mp4\nRecEncoder=obs_x264\nRecTracks=1\nRecSplitFile=true\nRecSplitFileTime=1440\nRecSplitFileSize=4096\n",
        plan.profile_name,
        plan.canvas_width,
        plan.canvas_height,
        plan.canvas_width,
        plan.canvas_height,
        plan.fps,
        ini_escape_path(&plan.save_dir.to_string_lossy()),
    )
}

fn scene_item(
    name: &str,
    source_uuid: &str,
    id: u32,
    pos_x: f64,
    pos_y: f64,
    bounds: Option<(f64, f64)>,
) -> Value {
    let (bounds_type, bounds_value) = match bounds {
        Some((w, h)) => (2, json!({"x": w, "y": h})),
        None => (0, json!({"x": 0.0, "y": 0.0})),
    };
    json!({
        "name": name,
        "source_uuid": source_uuid,
        "visible": true,
        "locked": false,
        "rot": 0.0,
        "pos": {"x": pos_x, "y": pos_y},
        "scale": {"x": 1.0, "y": 1.0},
        "align": 5,
        "bounds_type": bounds_type,
        "bounds_align": 0,
        "bounds_crop": false,
        "bounds": bounds_value,
        "crop_left": 0,
        "crop_top": 0,
        "crop_right": 0,
        "crop_bottom": 0,
        "id": id,
        "group_item_backup": false,
        "scale_filter": "disable",
        "blend_method": "default",
        "blend_type": "normal",
        "show": true,
        "hide_transition": {"duration": 0, "type": 0},
        "private_settings": {}
    })
}

fn source_entry(name: &str, uuid: &str, source_id: &str, settings: Value) -> Value {
    json!({
        "prev_ver": 486_539_266u64,
        "name": name,
        "uuid": uuid,
        "id": source_id,
        "versioned_id": source_id,
        "settings": settings,
        "mixers": 0,
        "sync": 0,
        "flags": 0,
        "volume": 1.0,
        "balance": 0.5,
        "enabled": true,
        "muted": false,
        "push-to-mute": false,
        "push-to-mute-delay": 0,
        "push-to-talk": false,
        "push-to-talk-delay": 0,
        "hotkeys": {},
        "deinterlace_mode": 0,
        "deinterlace_field_order": 0,
        "monitoring_type": 0,
        "private_settings": {}
    })
}

const PIP_WIDTH: f64 = 480.0;
const PIP_HEIGHT: f64 = 270.0;
const PIP_MARGIN: f64 = 24.0;

/// 生成专属场景集合 JSON：① 显示器采集（全屏）② 摄像头画中画（右下角固定 480×270）；无桌面音频/麦克风。
fn build_scene_json(plan: &ProfilePlan) -> Value {
    let scene_uuid = pseudo_uuid(&format!(
        "ccb-scene:{}:{}",
        plan.scene_name, plan.monitor_index
    ));
    let display_uuid = pseudo_uuid(&format!(
        "ccb-display:{}:{}",
        plan.monitor_index, plan.canvas_width
    ));
    let camera_uuid = pseudo_uuid(&format!(
        "ccb-camera:{}:{}:{}",
        plan.camera_device_id, plan.canvas_width, plan.canvas_height
    ));
    let pip_x = (plan.canvas_width as f64 - PIP_WIDTH - PIP_MARGIN).max(0.0);
    let pip_y = (plan.canvas_height as f64 - PIP_HEIGHT - PIP_MARGIN).max(0.0);
    let scene = source_entry(
        &plan.scene_source,
        &scene_uuid,
        "scene",
        json!({
            "id_counter": 3,
            "custom_size": false,
            "items": [
                scene_item(&plan.display_source, &display_uuid, 1, 0.0, 0.0, None),
                scene_item(&plan.camera_source, &camera_uuid, 2, pip_x, pip_y, Some((PIP_WIDTH, PIP_HEIGHT))),
            ]
        }),
    );
    // OBS 33 的 monitor_capture 用 `monitor_id`（设备路径字符串）选屏；`monitor` 序号不再可靠（会导致黑屏）。
    // 这里只写 method=2（Windows 10 Graphics Capture），monitor_id 在连接 OBS 后按属性列表实测选取并写入。
    let display = source_entry(
        &plan.display_source,
        &display_uuid,
        "monitor_capture",
        json!({"method": 2}),
    );
    let camera = source_entry(
        &plan.camera_source,
        &camera_uuid,
        "dshow_input",
        json!({
            "video_device_id": plan.camera_device_id,
            "res_type": 0,
            "buffering": false,
            "active": true,
            "audio_device_id": "disabled"
        }),
    );
    json!({
        "current_scene": plan.scene_source,
        "current_program_scene": plan.scene_source,
        "scene_order": [{"name": plan.scene_source}],
        "name": plan.scene_name,
        "sources": [scene, display, camera],
        "groups": [],
        "quick_transitions": [],
        "transitions": [
            {"name": "Fade", "id": "fade_transition", "versioned_id": "fade_transition", "settings": {}}
        ],
        "saved_projectors": [],
        "current_transition": "Fade",
        "transition_duration": 300,
        "preview_locked": false,
        "scaling_enabled": false,
        "scaling_level": 0,
        "scaling_off_x": 0.0,
        "scaling_off_y": 0.0,
        "virtual-camera": {"type2": 0, "type3": 0},
        "modules": {},
        "version": 2,
        "ccb_managed": true,
        "ccb_managed_by": "ccb-desktop",
        "ccb_managed_note": "本场景集合由 CTF-Astionax中枢 OBS 录像专用生成；不要手动作为用户主场景使用"
    })
}

fn profile_marker_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("ccb-obs-managed.json")
}

fn scene_marker_path(scenes_dir: &Path, scene_name: &str) -> PathBuf {
    scenes_dir.join(format!("{scene_name}.ccb-managed.json"))
}

fn backup_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().to_string();
    let bak = path.with_file_name(format!("{name}.ccb-bak-{}", now_ms()));
    fs::copy(path, &bak).ok().map(|_| bak)
}

/// 写入专属 Profile/场景（只在 `basic/profiles/CCB-Record` 与 `basic/scenes/CCB-Record.json`）。
/// 若同名文件不是中枢创建的，拒绝覆盖并返回中文错误。
fn write_profile_and_scene(obs_root: &Path, plan: &ProfilePlan) -> R<Value> {
    let profiles_dir = obs_root.join("basic").join("profiles");
    let scenes_dir = obs_root.join("basic").join("scenes");
    fs::create_dir_all(&profiles_dir).map_err(|e| format!("无法创建 OBS profiles 目录：{e}"))?;
    fs::create_dir_all(&scenes_dir).map_err(|e| format!("无法创建 OBS scenes 目录：{e}"))?;
    let profile_dir = profiles_dir.join(&plan.profile_name);
    let marker = profile_marker_path(&profile_dir);
    if profile_dir.exists() && !marker.exists() {
        return Err(format!(
            "OBS 配置目录 {} 已存在且不是中枢创建，已停止写入以免覆盖你原有的配置",
            profile_dir.display()
        ));
    }
    let scene_file = scenes_dir.join(format!("{}.json", plan.scene_name));
    if scene_file.exists() && !scene_marker_path(&scenes_dir, &plan.scene_name).exists() {
        let managed = read_json_limited(&scene_file, 8 * 1024 * 1024)
            .ok()
            .is_some_and(|v| v["ccb_managed"].as_bool() == Some(true));
        if !managed {
            return Err(format!(
                "OBS 场景集合 {} 已存在且不是中枢创建，已停止写入以免覆盖你原有的场景",
                scene_file.display()
            ));
        }
    }
    fs::create_dir_all(&profile_dir).map_err(|e| format!("无法创建专属 Profile 目录：{e}"))?;
    let mut backups: Vec<String> = Vec::new();
    if let Some(b) = backup_file(&profile_dir.join("basic.ini")) {
        backups.push(b.to_string_lossy().to_string());
    }
    if let Some(b) = backup_file(&scene_file) {
        backups.push(b.to_string_lossy().to_string());
    }
    let ini_path = profile_dir.join("basic.ini");
    fs::write(&ini_path, build_profile_ini(plan).as_bytes())
        .map_err(|e| format!("写入专属 Profile 失败：{e}"))?;
    write_json_atomic(
        &marker,
        &json!({
            "managed_by": "ccb-desktop",
            "kind": "profile",
            "profile": plan.profile_name,
            "updated_ms": now_ms()
        }),
    )?;
    write_json_atomic(&scene_file, &build_scene_json(plan))?;
    write_json_atomic(
        &scene_marker_path(&scenes_dir, &plan.scene_name),
        &json!({
            "managed_by": "ccb-desktop",
            "kind": "scene_collection",
            "scene": plan.scene_name,
            "updated_ms": now_ms()
        }),
    )?;
    Ok(json!({
        "profile": plan.profile_name,
        "profile_dir": profile_dir.to_string_lossy(),
        "profile_ini": ini_path.to_string_lossy(),
        "scene": plan.scene_name,
        "scene_file": scene_file.to_string_lossy(),
        "backups": backups,
        "canvas": {"width": plan.canvas_width, "height": plan.canvas_height},
        "monitor_index": plan.monitor_index,
        "camera_device_id": plan.camera_device_id,
        "save_dir": plan.save_dir.to_string_lossy(),
    }))
}

// ---------------------------------------------------------------------------
// 八、录制会话状态与状态快照
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct TestClipInfo {
    path: String,
    file_name: String,
    bytes: u64,
    started_ms: u64,
    ended_ms: u64,
}

impl TestClipInfo {
    fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "file_name": self.file_name,
            "bytes": self.bytes,
            "started_ms": self.started_ms,
            "ended_ms": self.ended_ms,
        })
    }
}

#[derive(Clone, Debug)]
struct SegmentRecord {
    index: u32,
    start_ms: u64,
    end_ms: Option<u64>,
    temp_path: Option<String>,
    file_name: Option<String>,
    final_path: Option<String>,
    bytes: Option<u64>,
    status: String,
}

impl SegmentRecord {
    fn to_json(&self) -> Value {
        json!({
            "index": self.index,
            "start_ms": self.start_ms,
            "end_ms": self.end_ms,
            "temp_path": self.temp_path,
            "file_name": self.file_name,
            "final_path": self.final_path,
            "bytes": self.bytes,
            "status": self.status,
        })
    }
}

#[derive(Clone, Debug)]
struct SessionState {
    phase: String,
    session_id: String,
    contest_id: String,
    contest_name: String,
    label: String,
    session_dir: Option<PathBuf>,
    test_dir: Option<PathBuf>,
    monitor_id: String,
    monitor_label: String,
    monitor_index: u32,
    camera_id: String,
    camera_name: String,
    duration_min: u32,
    segment_min: u32,
    started_ms: Option<u64>,
    ended_ms: Option<u64>,
    segment_index: u32,
    segment_started_ms: Option<u64>,
    current_temp: Option<PathBuf>,
    segments: Vec<SegmentRecord>,
    test_clip: Option<TestClipInfo>,
    warnings: Vec<String>,
    error: Option<String>,
    manifest_path: Option<String>,
    obs_version: String,
    obs_websocket_version: String,
    split_supported: Option<bool>,
    last_saved: Vec<String>,
    preview_source: String,
    /// 分段失败/分段异常告警：持续保留在后续心跳与快照中，直到恢复成功或用户确认。
    split_alert: Option<SplitAlert>,
    /// 分段失败后的下一次重试时间（毫秒时间戳）。
    split_retry_at_ms: Option<u64>,
    /// OBS 状态查询失联标记：不改变录制阶段、不自动停录、不伪造已停止。
    obs_lost: bool,
    obs_lost_since_ms: Option<u64>,
    obs_lost_error: Option<String>,
    /// 最近一次 GetRecordStatus 返回的已写字节数与输出时长（毫秒），仅用于容量估算。
    record_bytes: Option<u64>,
    record_duration_ms: Option<u64>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            session_id: String::new(),
            contest_id: String::new(),
            contest_name: String::new(),
            label: String::new(),
            session_dir: None,
            test_dir: None,
            monitor_id: String::new(),
            monitor_label: String::new(),
            monitor_index: 0,
            camera_id: String::new(),
            camera_name: String::new(),
            duration_min: 60,
            segment_min: 60,
            started_ms: None,
            ended_ms: None,
            segment_index: 0,
            segment_started_ms: None,
            current_temp: None,
            segments: Vec::new(),
            test_clip: None,
            warnings: Vec::new(),
            error: None,
            manifest_path: None,
            obs_version: String::new(),
            obs_websocket_version: String::new(),
            split_supported: None,
            last_saved: Vec::new(),
            preview_source: String::new(),
            split_alert: None,
            split_retry_at_ms: None,
            obs_lost: false,
            obs_lost_since_ms: None,
            obs_lost_error: None,
            record_bytes: None,
            record_duration_ms: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SplitAlert {
    kind: String,
    segment_index: u32,
    since_ms: u64,
    updated_ms: u64,
    attempts: u32,
    message: String,
}

impl SplitAlert {
    fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "segment_index": self.segment_index,
            "since_ms": self.since_ms,
            "updated_ms": self.updated_ms,
            "attempts": self.attempts,
            "message": self.message,
        })
    }

    fn warning_text(&self) -> String {
        if self.kind == "segment_anomaly" {
            format!(
                "分段告警（第 {} 段）：{}；告警保留到确认或恢复",
                self.segment_index, self.message
            )
        } else {
            format!(
                "分段告警（第 {} 段，已失败 {} 次）：{}；录制未停止，恢复成功后自动清除，或确认告警后清除",
                self.segment_index, self.attempts, self.message
            )
        }
    }
}

/// 对外可见的告警列表：分段告警置顶，并保留会话原有提示（去重）。
fn effective_warnings(s: &SessionState) -> Vec<String> {
    let mut out = Vec::with_capacity(s.warnings.len() + 1);
    if let Some(alert) = &s.split_alert {
        out.push(alert.warning_text());
    }
    for w in &s.warnings {
        if !out.contains(w) {
            out.push(w.clone());
        }
    }
    out
}

/// 记录一次自动分段失败：保留首次失败时间并累计次数，告警在后续心跳/快照中持续可见。
fn note_split_failure(session: &mut SessionState, err: &str, now: u64) {
    let prev = session
        .split_alert
        .as_ref()
        .filter(|a| a.kind == "split_failed");
    let (since_ms, attempts) = match prev {
        Some(a) => (a.since_ms, a.attempts.saturating_add(1)),
        None => (now, 1),
    };
    session.split_alert = Some(SplitAlert {
        kind: "split_failed".into(),
        segment_index: session.segment_index,
        since_ms,
        updated_ms: now,
        attempts,
        message: format!("自动分段失败：{err}"),
    });
    session.split_retry_at_ms = Some(now.saturating_add(SPLIT_RETRY_MS));
}

/// 分段过程异常（如旧段重命名失败）：无法自动恢复，保留到用户确认。
fn note_segment_anomaly(session: &mut SessionState, segment_index: u32, detail: String, now: u64) {
    let prev = session
        .split_alert
        .as_ref()
        .filter(|a| a.kind == "segment_anomaly" && a.segment_index == segment_index);
    let (since_ms, attempts) = match prev {
        Some(a) => (a.since_ms, a.attempts.saturating_add(1)),
        None => (now, 1),
    };
    session.split_alert = Some(SplitAlert {
        kind: "segment_anomaly".into(),
        segment_index,
        since_ms,
        updated_ms: now,
        attempts,
        message: detail,
    });
}

/// 分段请求成功（恢复）：清除请求级失败告警；封存异常需用户确认，不自动清除。
fn clear_split_failure_alert(session: &mut SessionState) {
    if session
        .split_alert
        .as_ref()
        .is_some_and(|a| a.kind == "split_failed")
    {
        session.split_alert = None;
    }
    session.split_retry_at_ms = None;
}

/// 用户确认当前分段告警；返回是否确实清除了告警。
fn ack_split_alert(session: &mut SessionState) -> bool {
    let had = session.split_alert.take().is_some();
    session.split_retry_at_ms = None;
    had
}

/// OBS 状态查询失联：只记录失联标记，不改变录制阶段、不自动停录、不伪造已停止。
fn mark_obs_lost(session: &mut SessionState, err: &str, now: u64) {
    if !session.obs_lost {
        session.obs_lost = true;
        session.obs_lost_since_ms = Some(now);
    }
    session.obs_lost_error = Some(err.to_string());
}

fn clear_obs_lost(session: &mut SessionState) {
    session.obs_lost = false;
    session.obs_lost_since_ms = None;
    session.obs_lost_error = None;
}

#[derive(Default)]
struct Inner {
    install: Option<ObsInstall>,
    install_at: Option<Instant>,
    running_at: Option<(Instant, bool)>,
    monitors: Vec<MonitorInfo>,
    monitors_at: Option<Instant>,
    cameras: Vec<CameraInfo>,
    cameras_at: Option<Instant>,
    devices_error: Option<String>,
    camera_error: Option<String>,
    client: Option<ObsClient>,
    ws_port: Option<u16>,
    connect_attempts: Option<u32>,
    obs_version_connected: Option<String>,
    ws_version_connected: Option<String>,
    split_supported: Option<bool>,
    last_error: Option<String>,
    session: SessionState,
    /// 录制专用托盘图标是否已创建（标题 `<赛事名>-录像`）。
    rec_tray: bool,
    config: Option<ObsConfig>,
    config_path: Option<String>,
    config_error: Option<String>,
    default_root: Option<PathBuf>,
    paths_cache: Option<(String, Instant, Value)>,
    timer_generation: u64,
    timer_running: bool,
    last_liveness_tick: u64,
}

#[derive(Clone, Default)]
pub struct ObsState(Arc<Mutex<Inner>>);

fn lock_state(state: &ObsState) -> R<std::sync::MutexGuard<'_, Inner>> {
    state
        .0
        .lock()
        .map_err(|_| "OBS 录像状态异常（锁损坏）".into())
}

fn default_recordings_root() -> PathBuf {
    if let Some(p) = super::storage_default("recordings_dir") {
        return p;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("CCB-ZC")
        .join("recordings")
}

fn required_bytes(duration_min: u32) -> u64 {
    // 按 16 Mbps（约 2 MB/s）估算，加 512 MiB 封段余量
    duration_min as u64 * 60 * 2_000_000 + 512 * 1024 * 1024
}

fn gib(v: u64) -> f64 {
    v as f64 / 1_073_741_824.0
}

fn nearest_existing(path: &Path) -> Option<PathBuf> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.exists() {
            return Some(p.to_path_buf());
        }
        cur = p.parent();
    }
    None
}

fn probe_write_dir(dir: &Path) -> R<()> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建保存目录 {}：{e}", dir.display()))?;
    let probe = dir.join(format!(".ccb-obs-write-probe-{}", std::process::id()));
    fs::write(&probe, b"ccb")
        .map_err(|e| format!("保存目录不可写（{}）：{e}", dir.display()))
        .and_then(|_| fs::remove_file(&probe).map_err(|e| format!("保存目录探测文件清理失败：{e}")))
}

fn paths_view(inner: &mut Inner, session_dir: &Path, duration_min: u32, refresh: bool) -> Value {
    let key = format!("{}|{}", session_dir.display(), duration_min);
    if !refresh
        && let Some((k, at, v)) = &inner.paths_cache
        && *k == key
        && at.elapsed() < Duration::from_secs(10)
    {
        return v.clone();
    }
    let exists = session_dir.is_dir();
    let probe_dir = if exists {
        session_dir.to_path_buf()
    } else {
        nearest_existing(session_dir).unwrap_or_else(|| session_dir.to_path_buf())
    };
    let (writable, writable_error) = match probe_write_dir(&probe_dir) {
        Ok(()) => (true, None),
        Err(e) => (false, Some(e)),
    };
    let free_bytes = ccb_capture::free_space(&probe_dir).ok();
    let required = required_bytes(duration_min);
    let free_ok = free_bytes.map(|f| f >= required);
    let value = json!({
        "recordings_root": session_dir.parent().map(|p| p.to_string_lossy().to_string()),
        "session_dir": session_dir.to_string_lossy(),
        "test_dir": session_dir.join(DEFAULT_TEST_DIR).to_string_lossy(),
        "exists": exists,
        "writable": writable,
        "writable_error": writable_error,
        "probing_dir": probe_dir.to_string_lossy(),
        "free_bytes": free_bytes,
        "required_bytes": required,
        "free_ok": free_ok,
    });
    inner.paths_cache = Some((key, Instant::now(), value.clone()));
    value
}

fn manifest_json(s: &SessionState) -> Value {
    json!({
        "schema": "ccb-obs-recording-session/1",
        "session_id": s.session_id,
        "contest_id": s.contest_id,
        "contest_name": s.contest_name,
        "label": s.label,
        "title": format!("{}-录像", if s.label.is_empty() { "未命名赛事" } else { &s.label }),
        "duration_min": s.duration_min,
        "segment_min": s.segment_min,
        "monitor": {"id": s.monitor_id, "label": s.monitor_label, "index": s.monitor_index},
        "camera": {"id": s.camera_id, "name": s.camera_name},
        "obs_version": s.obs_version,
        "obs_websocket_version": s.obs_websocket_version,
        "split_supported": s.split_supported,
        "started_ms": s.started_ms,
        "ended_ms": s.ended_ms,
        "phase": s.phase,
        "segments": s.segments.iter().map(SegmentRecord::to_json).collect::<Vec<_>>(),
        "warnings": effective_warnings(s),
        "error": s.error,
        "split_alert": s.split_alert.as_ref().map(SplitAlert::to_json),
        "obs_lost": s.obs_lost,
        "obs_lost_since_ms": s.obs_lost_since_ms,
        "obs_lost_error": s.obs_lost_error,
        "test_clips": s.test_clip.iter().map(TestClipInfo::to_json).collect::<Vec<_>>(),
        "updated_ms": now_ms(),
    })
}

fn write_manifest(s: &SessionState) -> R<PathBuf> {
    let dir = s
        .session_dir
        .clone()
        .ok_or("缺少本场录像目录，无法写入录像清单")?;
    let path = dir.join("recording-session.json");
    write_json_atomic(&path, &manifest_json(s))?;
    Ok(path)
}


/// 只读同步：中枢重启后在 OBS 仍在录制时，从本场 recording-session.json 与 OBS GetRecordStatus 合成状态快照。
/// 不发送任何开始/停止/配置指令，不干扰正在进行的录制。
fn external_recording_session_json(
    session_dir: &Path,
    now: u64,
    status: &Value,
) -> Option<Value> {
    let path = session_dir.join("recording-session.json");
    let text = fs::read_to_string(&path).ok()?;
    let m: Value = serde_json::from_str(&text).ok()?;
    if m["phase"].as_str() != Some("recording") || !m["ended_ms"].is_null() {
        return None;
    }
    let started_ms = m["started_ms"].as_u64().unwrap_or(now);
    let duration_min = m["duration_min"].as_u64().unwrap_or(60) as u32;
    let segment_min = m["segment_min"].as_u64().unwrap_or(60) as u32;
    let duration_ms = duration_min as u64 * 60_000;
    let elapsed = now.saturating_sub(started_ms);
    let remaining = duration_ms.saturating_sub(elapsed);
    let segments = m["segments"].as_array().cloned().unwrap_or_default();
    let last = segments.last();
    let seg_index = last
        .and_then(|v| v["index"].as_u64())
        .unwrap_or(1) as u32;
    let seg_start = last
        .and_then(|v| v["start_ms"].as_u64())
        .unwrap_or(started_ms);
    let seg_elapsed = now.saturating_sub(seg_start);
    let seg_ms = segment_min as u64 * 60_000;
    let next_split = if segment_min < duration_min {
        seg_ms.saturating_sub(seg_elapsed)
    } else {
        remaining
    };
    let test_clip = m["test_clips"]
        .as_array()
        .and_then(|a| a.last())
        .cloned()
        .unwrap_or(Value::Null);
    let monitor = m.get("monitor").cloned().unwrap_or(Value::Null);
    let camera = m.get("camera").cloned().unwrap_or(Value::Null);
    Some(json!({
        "phase": "recording",
        "session_id": m["session_id"],
        "contest_id": m["contest_id"],
        "contest_name": m["contest_name"],
        "label": m["label"],
        "title": m["title"],
        "session_dir": session_dir.to_string_lossy(),
        "test_dir": session_dir.join(DEFAULT_TEST_DIR).to_string_lossy(),
        "duration_min": duration_min,
        "segment_min": segment_min,
        "monitor_id": monitor["id"],
        "monitor_label": monitor["label"],
        "camera_id": camera["id"],
        "camera_name": camera["name"],
        "started_ms": started_ms,
        "ended_ms": Value::Null,
        "elapsed_ms": elapsed,
        "remaining_ms": remaining,
        "segment_index": seg_index,
        "segment_started_ms": seg_start,
        "segment_elapsed_ms": seg_elapsed,
        "next_split_ms": next_split,
        "segments": segments,
        "test_clip": test_clip,
        "warnings": m["warnings"].clone(),
        "error": Value::Null,
        "split_alert": m["split_alert"].clone(),
        "obs_lost": false,
        "obs_lost_since_ms": Value::Null,
        "obs_lost_error": Value::Null,
        "manifest_path": path.to_string_lossy(),
        "obs_version": m["obs_version"],
        "obs_websocket_version": m["obs_websocket_version"],
        "split_supported": m["split_supported"],
        "last_saved": json!([]),
        "preview_source": "OBS 外部录制（只读状态同步）",
        "write_bytes": status["outputBytes"].as_u64(),
        "write_bytes_per_sec": Value::Null,
        "capacity_seconds": Value::Null,
        "earliest_exhaust_ms": Value::Null,
    }))
}

fn session_json(s: &SessionState, now: u64) -> Value {
    let duration_ms = s.duration_min as u64 * 60_000;
    let (elapsed, remaining, seg_elapsed, next_split) = match s.phase.as_str() {
        "recording" => {
            let started = s.started_ms.unwrap_or(now);
            let elapsed = now.saturating_sub(started);
            let seg_start = s.segment_started_ms.unwrap_or(started);
            let seg_elapsed = now.saturating_sub(seg_start);
            let seg_ms = s.segment_min as u64 * 60_000;
            let next_split = if s.segment_min < s.duration_min {
                seg_ms.saturating_sub(seg_elapsed)
            } else {
                duration_ms.saturating_sub(elapsed)
            };
            (
                elapsed,
                duration_ms.saturating_sub(elapsed),
                seg_elapsed,
                next_split,
            )
        }
        "stopping" | "stopped" | "error" => {
            let ended = s.ended_ms.unwrap_or(now);
            let elapsed = s.started_ms.map(|st| ended.saturating_sub(st)).unwrap_or(0);
            let seg_start = s.segment_started_ms.unwrap_or(ended);
            let seg_elapsed = s
                .started_ms
                .map(|_| ended.saturating_sub(seg_start))
                .unwrap_or(0);
            (elapsed, duration_ms.saturating_sub(elapsed), seg_elapsed, 0)
        }
        _ => (0, duration_ms, 0, duration_ms),
    };
    json!({
        "phase": s.phase,
        "session_id": s.session_id,
        "contest_id": s.contest_id,
        "contest_name": s.contest_name,
        "label": s.label,
        "title": format!("{}-录像", if s.label.is_empty() { "未命名赛事" } else { &s.label }),
        "session_dir": s.session_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
        "test_dir": s.test_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
        "duration_min": s.duration_min,
        "segment_min": s.segment_min,
        "monitor_id": s.monitor_id,
        "monitor_label": s.monitor_label,
        "camera_id": s.camera_id,
        "camera_name": s.camera_name,
        "started_ms": s.started_ms,
        "ended_ms": s.ended_ms,
        "elapsed_ms": elapsed,
        "remaining_ms": remaining,
        "segment_index": s.segment_index,
        "segment_started_ms": s.segment_started_ms,
        "segment_elapsed_ms": seg_elapsed,
        "next_split_ms": next_split,
        "segments": s.segments.iter().map(SegmentRecord::to_json).collect::<Vec<_>>(),
        "test_clip": s.test_clip.as_ref().map(TestClipInfo::to_json),
        "warnings": effective_warnings(s),
        "error": s.error,
        "split_alert": s.split_alert.as_ref().map(SplitAlert::to_json),
        "obs_lost": s.obs_lost,
        "obs_lost_since_ms": s.obs_lost_since_ms,
        "obs_lost_error": s.obs_lost_error,
        "manifest_path": s.manifest_path,
        "obs_version": s.obs_version,
        "obs_websocket_version": s.obs_websocket_version,
        "split_supported": s.split_supported,
        "last_saved": s.last_saved,
        "preview_source": s.preview_source,
        "write_bytes": s.record_bytes,
        "write_bytes_per_sec": Value::Null,
        "capacity_seconds": Value::Null,
        "earliest_exhaust_ms": Value::Null,
    })
}

/// 磁盘保留余量：估算可用时长时扣除 512 MiB，避免把系统盘写满。
const CAPACITY_RESERVE_BYTES: u64 = 512 * 1024 * 1024;

/// 按 OBS 实测写入字节数/输出时长与保存目录剩余空间估算可用秒数与最早耗尽时刻。
/// 缺少写入速度或剩余空间（或输出时长不足 1 秒、空间不大于保留余量）时返回 None（前端显示“未知”）。
fn capacity_estimate(
    bytes: Option<u64>,
    duration_ms: Option<u64>,
    free_bytes: Option<u64>,
    now_ms: u64,
) -> Option<Value> {
    let bytes = bytes?;
    let duration_ms = duration_ms?;
    let free = free_bytes?;
    if bytes == 0 || duration_ms < 1000 || free <= CAPACITY_RESERVE_BYTES {
        return None;
    }
    let bytes_per_sec = (bytes as f64) * 1000.0 / (duration_ms as f64);
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 1.0 {
        return None;
    }
    let usable = (free - CAPACITY_RESERVE_BYTES) as f64;
    let seconds = (usable / bytes_per_sec).floor().max(0.0) as u64;
    let exhaust = now_ms.saturating_add(seconds.saturating_mul(1000));
    Some(json!({
        "write_bytes_per_sec": bytes_per_sec.round() as u64,
        "capacity_seconds": seconds,
        "earliest_exhaust_ms": exhaust,
    }))
}

fn obs_view(inner: &Inner, install: &ObsInstall, running: bool, ws: &WsSettings) -> Value {
    let obs_lost = inner.session.obs_lost;
    let connected = inner.client.is_some() && !obs_lost;
    let version_ok = install
        .version
        .as_deref()
        .and_then(version_major)
        .map(|major| major >= 28);
    let compatible = install.installed && version_ok != Some(false);
    let ws_reachable = if running
        && ws.enabled
        && let Some(port) = ws.port
    {
        TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(150),
        )
        .is_ok()
    } else {
        false
    };
    let ver = install.version.clone().unwrap_or_else(|| "版本未知".into());
    let (state, state_text) = if !install.installed {
        ("not_installed", "未安装 OBS Studio".to_string())
    } else if version_ok == Some(false) {
        (
            "incompatible",
            format!(
                "OBS 版本过旧（{ver}）：需要 OBS 28 及以上，推荐 31+（支持 SetRecordDirectory / SplitRecordFile）"
            ),
        )
    } else if obs_lost {
        (
            "connection_lost",
            format!(
                "OBS 状态失联（查询失败）：{}；录制未自动停止，恢复后自动清除",
                inner
                    .session
                    .obs_lost_error
                    .as_deref()
                    .unwrap_or("无法查询 OBS 录制状态")
            ),
        )
    } else if connected {
        (
            "connected",
            format!(
                "OBS 已就绪 · OBS {} · WebSocket {}",
                inner.obs_version_connected.as_deref().unwrap_or(&ver),
                inner.ws_version_connected.as_deref().unwrap_or("v5")
            ),
        )
    } else if running && !ws.enabled {
        (
            "websocket_disabled",
            "OBS 正在运行，但尚未启用本机 WebSocket：请退出 OBS 后由中枢重新启动，或手动在 OBS 中启用 WebSocket".to_string(),
        )
    } else if running && !ws_reachable {
        (
            "websocket_unresponsive",
            "OBS 状态失联：OBS 正在运行，但 WebSocket 端口未响应".to_string(),
        )
    } else if !running {
        (
            "installed_not_running",
            format!(
                "已安装 OBS {ver}（未运行；点“开始实时预览”时由中枢以专属配置 {PROFILE_NAME} 启动）"
            ),
        )
    } else {
        ("unknown", "OBS 状态未知".to_string())
    };
    let notes = json!([
        "新录像只走 OBS Studio，不会回退旧的内置 FFmpeg 录制；旧录像仍可在「录像与截图」查看与核验。",
        "本版本不自动下载/安装 OBS：点“下载 OBS”只打开 obsproject.com 官方页面；GitHub obs-studio releases 为备用官方源。",
        "独立录制宿主进程：OBS 由中枢以独立进程启动、旧版 `--recorder` 也是独立进程，中控关闭/重启不终止正在进行的录制；制作中关闭主窗口只隐藏到托盘，录制期间显示独立录像托盘图标 `<赛事名>-录像`，如需结束请先停止录制。",
        "OBS 启动后 WebSocket 握手完成不代表已就绪：GetVersion 等关键请求遇到代码 207 时会自动按 300ms→1s 退避重试（总约 12 秒），诊断信息包含尝试次数。",
        "OBS WebSocket 仅连接 127.0.0.1；密码沿用 OBS 自身保存的 WebSocket 配置（global.ini 或新版 plugin_config/obs-websocket/config.json，未使用 DPAPI 另存），日志与界面不输出密码。",
        "专属场景不含麦克风/桌面音频源（摄像头音频设为 disabled）；录制输出为 Advanced + hybrid_mp4（RecTracks=1 保留一条静音 AAC 轨；实测 RecTracks=0 会让 OBS 32 起录卡住）。",
        "自动分段：中枢按分段间隔调用 obs-websocket SplitRecordFile（5.5+，hybrid_mp4 在下一个关键帧生效）；OBS 原生 RecSplit 设为 1440 分钟/4096 MiB 仅作兜底，不支持时会明确报错而不是伪造分段。",
        "录制成片可在中枢内直接回放（本地只读媒体协议，按 Range 分片读取），也可点“用系统播放器打开”。"
    ]);
    json!({
        "installed": install.installed,
        "version": install.version,
        "path": install.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        "source": install.source,
        "running": running,
        "state": state,
        "state_text": state_text,
        "ready": connected && compatible,
        "connected": connected,
        "compatible": compatible,
        "version_ok": version_ok,
        "split_supported": inner.split_supported,
        "websocket": {
            "enabled": ws.enabled,
            "port": ws.port,
            "auth_required": if ws.enabled { Some(ws.auth_required) } else { None },
            "reachable": ws_reachable,
        },
        "download_url": DOWNLOAD_URL,
        "releases_url": RELEASES_URL,
        "error": install.error,
        "connect_attempts": inner.connect_attempts,
        "notes": notes,
    })
}

fn load_config_for(
    contest_dir: &Path,
    contest_id: &str,
    contest_name: &str,
) -> (ObsConfig, Option<String>) {
    match read_config_file(contest_dir, contest_name) {
        Ok(Some(stored)) => match parse_config_value(&stored.to_json(), contest_id, contest_name) {
            Ok(cfg) => (cfg, None),
            Err(e) => (ObsConfig::defaults(contest_id, contest_name), Some(e)),
        },
        Ok(None) => (ObsConfig::defaults(contest_id, contest_name), None),
        Err(e) => (ObsConfig::defaults(contest_id, contest_name), Some(e)),
    }
}

/// 录制作业期间：主窗口标题与独立录像托盘图标均随赛事命名（`<赛事名>-录像`）。
/// 关闭主窗口只是隐藏（主进程与 OBS 继续录制）；停止/待机后移除独立托盘并恢复窗口标题。
fn sync_recording_shell(app: &AppHandle, inner: &mut Inner, title: &str, phase: &str) {
    let active = matches!(
        phase,
        "preview" | "testing" | "tested" | "starting" | "recording" | "stopping"
    );
    let win_title = if active { title } else { "CTF-Astionax中枢" };
    if let Some(win) = app.get_webview_window("main")
        && win.title().map(|t| t != win_title).unwrap_or(true)
    {
        let _ = win.set_title(win_title);
    }
    if active {
        if !inner.rec_tray {
            let Some(icon) = app.default_window_icon().cloned() else {
                return;
            };
            let mut builder = tauri::tray::TrayIconBuilder::with_id(REC_TRAY_ID)
                .icon(icon)
                .tooltip(title)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, e| {
                    if matches!(
                        e,
                        tauri::tray::TrayIconEvent::Click {
                            button: tauri::tray::MouseButton::Left,
                            button_state: tauri::tray::MouseButtonState::Up,
                            ..
                        }
                    ) && let Some(w) = tray.app_handle().get_webview_window("main")
                    {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                });
            if let Ok(item) =
                tauri::menu::MenuItem::with_id(app, "open", "打开 CTF-Astionax中枢", true, None::<&str>)
                && let Ok(menu) = tauri::menu::Menu::with_items(app, &[&item])
            {
                builder = builder.menu(&menu).on_menu_event(|app, e| {
                    if e.id().as_ref() == "open"
                        && let Some(w) = app.get_webview_window("main")
                    {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                });
            }
            if builder.build(app).is_ok() {
                inner.rec_tray = true;
            }
        }
        if let Some(tray) = app.tray_by_id(REC_TRAY_ID) {
            let _ = tray.set_tooltip(Some(title));
            let _ = tray.set_title(Some(title));
        }
    } else if inner.rec_tray {
        let _ = app.remove_tray_by_id(REC_TRAY_ID);
        inner.rec_tray = false;
    }
}

fn build_snapshot(app: &AppHandle, args: &Value, refresh: bool) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let mut inner = lock_state(&state)?;
    let now_i = Instant::now();
    if refresh
        || inner.install.is_none()
        || inner
            .install_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(8))
    {
        inner.install = Some(detect_install(None));
        inner.install_at = Some(now_i);
    }
    if refresh
        || inner
            .running_at
            .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(3))
    {
        let running = obs_running();
        inner.running_at = Some((Instant::now(), running));
        if !running {
            inner.client = None;
        }
    }
    if refresh
        || inner
            .monitors_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(20))
        || inner.monitors.is_empty()
    {
        match enumerate_monitors(app) {
            Ok(list) => {
                inner.monitors = list;
                inner.devices_error = None;
            }
            Err(e) => inner.devices_error = Some(e),
        }
        inner.monitors_at = Some(Instant::now());
    }
    if refresh
        || inner
            .cameras_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(20))
    {
        match enumerate_cameras() {
            Ok(list) => {
                inner.cameras = list;
                inner.camera_error = None;
            }
            Err(e) => {
                inner.cameras = Vec::new();
                inner.camera_error = Some(e);
            }
        }
        inner.cameras_at = Some(Instant::now());
    }
    let contest_id = args["contest_id"].as_str().unwrap_or("").trim().to_string();
    let contest_name = args["contest_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let root = match args["recordings_root"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => PathBuf::from(s),
        None => {
            if inner.default_root.is_none() {
                inner.default_root = Some(default_recordings_root());
            }
            inner.default_root.clone().unwrap_or_default()
        }
    };
    let session_dir = session_dir_for(&root, &contest_id);
    let (cfg, cfg_error) = load_config_for(&session_dir, &contest_id, &contest_name);
    let cfg_path = config_file_in(&session_dir);
    inner.config = Some(cfg.clone());
    inner.config_path = Some(cfg_path.to_string_lossy().to_string());
    inner.config_error = cfg_error.clone();

    let install = inner.install.clone().unwrap_or(ObsInstall {
        installed: false,
        path: None,
        version: None,
        source: "none".into(),
        error: None,
    });
    let running = inner.running_at.map(|(_, r)| r).unwrap_or(false);
    let ws = appdata_obs_dir()
        .map(|root| read_ws_settings(&root))
        .unwrap_or(WsSettings {
            enabled: false,
            port: None,
            auth_required: true,
            password: None,
        });
    let obs = obs_view(&inner, &install, running, &ws);
    let paths = paths_view(&mut inner, &session_dir, cfg.duration_min, refresh);
    let now = now_ms();
    let mut session = session_json(&inner.session, now);
    // 中枢重启但 OBS 仍在录制：只读查询 OBS 状态并同步本场录制清单，不打断录制。
    if inner.session.phase == "idle" && running {
        if let Some(port) = ws.port {
            let policy = RetryPolicy { initial_ms: 100, max_ms: 250, budget_ms: 900 };
            if let Ok(mut client) = ObsClient::connect_with_policy(
                port,
                ws.password.as_deref(),
                Duration::from_millis(800),
                policy,
            ) {
                if let Ok(st) = client.request("GetRecordStatus", json!({})) {
                    if st["outputActive"].as_bool() == Some(true) {
                        if let Some(ext) = external_recording_session_json(&session_dir, now, &st) {
                            session = ext;
                        }
                    }
                }
            }
        }
    }
    // C30：仅在录制中且拿到实测写入速度与磁盘剩余空间时给出估算；否则保持 null（UI 显示“未知”）。
    if inner.session.phase == "recording" {
        let free_bytes = paths.get("free_bytes").and_then(Value::as_u64);
        if let Some(est) = capacity_estimate(
            inner.session.record_bytes,
            inner.session.record_duration_ms,
            free_bytes,
            now,
        ) {
            session["write_bytes_per_sec"] = est["write_bytes_per_sec"].clone();
            session["capacity_seconds"] = est["capacity_seconds"].clone();
            session["earliest_exhaust_ms"] = est["earliest_exhaust_ms"].clone();
        }
    }
    let title_label = if inner.session.phase != "idle" && !inner.session.label.is_empty() {
        inner.session.label.clone()
    } else {
        cfg.label.clone()
    };
    let shell_title = format!("{title_label}-录像");
    let shell_phase = inner.session.phase.clone();
    sync_recording_shell(app, &mut inner, &shell_title, &shell_phase);
    Ok(json!({
        "title": shell_title,
        "obs": obs,
        "monitors": inner.monitors.iter().map(MonitorInfo::to_json).collect::<Vec<_>>(),
        "cameras": inner.cameras.iter().map(CameraInfo::to_json).collect::<Vec<_>>(),
        "devices_error": inner.devices_error,
        "camera_error": inner.camera_error,
        "config": cfg.to_json(),
        "config_path": inner.config_path,
        "config_error": cfg_error,
        "paths": paths,
        "session": session,
        "checked_ms": now,
    }))
}

// ---------------------------------------------------------------------------
// 九、OBS 启动连接、预览、测试短片、正式录制与分段
// ---------------------------------------------------------------------------

fn resolve_root(args: &Value, inner: &mut Inner) -> PathBuf {
    match args["recordings_root"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => PathBuf::from(s),
        None => {
            if inner.default_root.is_none() {
                inner.default_root = Some(default_recordings_root());
            }
            inner.default_root.clone().unwrap_or_default()
        }
    }
}

fn config_and_dirs(inner: &mut Inner, args: &Value) -> R<(ObsConfig, PathBuf, PathBuf)> {
    let contest_id = args["contest_id"].as_str().unwrap_or("").trim().to_string();
    let contest_name = args["contest_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let root = resolve_root(args, inner);
    let session_dir = session_dir_for(&root, &contest_id);
    let cfg = parse_config_value(args, &contest_id, &contest_name)?;
    Ok((cfg, session_dir, root))
}

fn resolve_selection(
    cfg: &ObsConfig,
    monitors: &[MonitorInfo],
    cameras: &[CameraInfo],
) -> R<(MonitorInfo, CameraInfo)> {
    if monitors.is_empty() {
        return Err("未检测到可用显示器，无法开始录像".into());
    }
    let monitor = if cfg.monitor_id.trim().is_empty() {
        monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .cloned()
            .ok_or("未检测到可用显示器")?
    } else {
        monitors
            .iter()
            .find(|m| m.id == cfg.monitor_id)
            .cloned()
            .ok_or_else(|| format!("所选显示器已不存在（{}），请重新选择后再试", cfg.monitor_id))?
    };
    if cameras.is_empty() {
        return Err("未检测到摄像头，无法开始录像：请确认内置或外接摄像头已连接后重试".into());
    }
    let camera = if cfg.camera_id.trim().is_empty() {
        cameras
            .iter()
            .find(|c| c.built_in)
            .or_else(|| cameras.first())
            .cloned()
            .ok_or("未检测到摄像头，无法开始录像")?
    } else {
        cameras
            .iter()
            .find(|c| c.id == cfg.camera_id)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "所选摄像头已不可用（{}）：可能被拔出或被占用，请重新选择后再试",
                    if cfg.camera_name.trim().is_empty() {
                        cfg.camera_id.as_str()
                    } else {
                        cfg.camera_name.as_str()
                    }
                )
            })?
    };
    Ok((monitor, camera))
}

fn launch_obs(install: &ObsInstall) -> R<()> {
    let exe = install.path.as_ref().ok_or("OBS 可执行文件路径缺失")?;
    let dir = exe.parent().ok_or("OBS 安装目录无法确定")?;
    Command::new(exe)
        .current_dir(dir)
        .args([
            "--profile",
            PROFILE_NAME,
            "--collection",
            SCENE_NAME,
            "--minimize-to-tray",
            "--disable-shutdown-check",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 OBS 失败：{e}"))?;
    Ok(())
}

fn wait_port(port: u16, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(400));
    }
}

const DS_CAPTURE_GUID: &str = "65e8773d-8f56-11d0-a3b9-00a0c9223196";

/// `dshow_input` 的 `video_device_id` 不是裸 PNPDeviceID：实测 OBS 32 + obs-websocket 5.6.3 存的是
/// `<友好名>:\\?\<PNP 小写，分隔符写作 #22>#22{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global`，
/// 只写裸 PNPDeviceID 时 OBS 日志报 “DecodeDeviceId failed / Video configuration failed”。
/// 这里按实测格式生成；连接 OBS 后 `calibrate_camera_input` 还会用 OBS 实际枚举值兜底校准。
fn dshow_device_id(camera: &CameraInfo) -> String {
    let name = camera.name.trim();
    let lower = camera.id.trim().to_lowercase();
    let parts: Vec<&str> = lower.split('\\').filter(|p| !p.is_empty()).collect();
    if name.is_empty() || parts.len() < 2 {
        return camera.id.clone();
    }
    format!(
        "{}:\\\\?\\{}#22{{{}}}\\global",
        name,
        parts.join("#22"),
        DS_CAPTURE_GUID
    )
}

fn calibrate_camera_input(client: &mut ObsClient, camera: &CameraInfo, warnings: &mut Vec<String>) {
    let Ok(props) = client.request(
        "GetInputPropertiesListPropertyItems",
        json!({"inputName": CAMERA_SOURCE, "propertyName": "video_device_id"}),
    ) else {
        return;
    };
    let items = props["propertyItems"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let current = client
        .request("GetInputSettings", json!({"inputName": CAMERA_SOURCE}))
        .ok()
        .and_then(|v| {
            v["inputSettings"]["video_device_id"]
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let mut chosen: Option<String> = None;
    for item in &items {
        if item["itemValue"].as_str() == Some(camera.id.as_str()) {
            chosen = item["itemValue"].as_str().map(str::to_owned);
            break;
        }
    }
    if chosen.is_none() {
        let target = camera.name.trim().to_lowercase();
        if !target.is_empty() {
            for item in &items {
                let name = item["itemName"].as_str().unwrap_or("").to_lowercase();
                if name == target || name.starts_with(&target) {
                    chosen = item["itemValue"].as_str().map(str::to_owned);
                    break;
                }
            }
        }
    }
    if let Some(value) = chosen

        && value != current
        && client
            .request(
                "SetInputSettings",
                json!({"inputName": CAMERA_SOURCE, "inputSettings": {"video_device_id": value}, "overlay": true}),
            )
            .is_ok()
    {
        warnings.push(format!(
            "已按 OBS 实际设备列表校准摄像头设备 ID（{}）",
            camera.name
        ));
    }
}

/// 解析 OBS `monitor_capture.monitor_id` 属性列表：只保留可用且非空的 `(itemName, itemValue)`。
fn monitor_id_items(props: &Value) -> Vec<(String, String)> {
    props["propertyItems"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|it| it["itemEnabled"].as_bool() != Some(false))
                .filter_map(|it| {
                    let value = it["itemValue"].as_str().unwrap_or("").trim();
                    if value.is_empty() {
                        return None;
                    }
                    let name = it["itemName"].as_str().unwrap_or("").to_string();
                    Some((name, value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 从 OBS 的 `monitor_id` 属性列表里选出要录制的显示器设备路径：
/// 1. 优先按 `itemName` 里的几何信息（`宽x高 @ x,y`）精确匹配，避免依赖枚举顺序；
/// 2. 主屏再匹配属性名里的「主显示器 / primary」；
/// 3. 其次按显示器序号（0 为第一项；越界回退第一项）；
/// 4. 列表为空返回 None（调用方回退旧版 `monitor` 序号设置）；越界且现有值仍有效时保留现有值。
fn pick_monitor_id(
    items: &[(String, String)],
    primary: bool,
    geometry: Option<&str>,
    monitor_index: u32,
    current: &str,
) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    if let Some((_, v)) = geometry
        .filter(|g| !g.is_empty())
        .and_then(|geom| items.iter().find(|(name, _)| name.contains(geom)))
    {
        return Some(v.clone());
    }
    if let Some((_, v)) = items.iter().find(|(name, _)| {
        primary && (name.contains("主显示器") || name.to_lowercase().contains("primary"))
    }) {
        return Some(v.clone());
    }
    if let Some((_, v)) = items.get(monitor_index as usize) {
        return Some(v.clone());
    }
    let current_valid = !current.is_empty() && items.iter().any(|(_, v)| v == current);
    if current_valid {
        return Some(current.to_string());
    }
    items.first().map(|(_, v)| v.clone())
}

/// 选择并应用显示器采集源：OBS 33 只认 `monitor_id`（设备路径），`monitor` 序号会导致黑屏。
fn apply_display_monitor(
    client: &mut ObsClient,
    monitor: &MonitorInfo,
    warnings: &mut Vec<String>,
) {
    let items = client
        .request(
            "GetInputPropertiesListPropertyItems",
            json!({"inputName": DISPLAY_SOURCE, "propertyName": "monitor_id"}),
        )
        .ok()
        .map(|v| monitor_id_items(&v))
        .unwrap_or_default();
    let cur = client
        .request("GetInputSettings", json!({"inputName": DISPLAY_SOURCE}))
        .ok();
    let cur_settings = cur.as_ref().map(|v| &v["inputSettings"]);
    let cur_id = cur_settings
        .and_then(|s| s["monitor_id"].as_str())
        .unwrap_or("")
        .to_string();
    let cur_method = cur_settings.and_then(|s| s["method"].as_i64());
    let cur_monitor = cur_settings
        .and_then(|s| s["monitor"].as_str())
        .unwrap_or("")
        .to_string();
    let geometry = format!(
        "{}x{} @ {},{}",
        monitor.width, monitor.height, monitor.x, monitor.y
    );
    if let Some(chosen) = pick_monitor_id(
        &items,
        monitor.primary,
        Some(&geometry),
        monitor.index,
        &cur_id,
    ) {
        if cur_id != chosen || cur_method != Some(2) {
            let applied = client.request(
                "SetInputSettings",
                json!({
                    "inputName": DISPLAY_SOURCE,
                    "inputSettings": {"method": 2, "monitor_id": chosen},
                    "overlay": true
                }),
            );
            if applied.is_ok() {
                warnings.push(format!(
                    "已把显示采集切到 {}（OBS monitor_id）",
                    monitor.label
                ));
            } else {
                warnings.push(format!(
                    "切换显示采集到 {} 失败：请检查 OBS 显示器采集源",
                    monitor.label
                ));
            }
        }
    } else {
        // 旧版 OBS 没有 monitor_id 属性：回退到旧的 monitor 序号设置。
        let want = monitor.index.to_string();
        if cur_monitor != want
            && client
                .request(
                    "SetInputSettings",
                    json!({
                        "inputName": DISPLAY_SOURCE,
                        "inputSettings": {"method": "0", "monitor": want},
                        "overlay": true
                    }),
                )
                .is_ok()
        {
            warnings.push(format!("已把显示采集切到 {}", monitor.label));
        }
    }
}

fn display_scene_item_id(client: &mut ObsClient) -> Option<i64> {
    let items = client
        .request("GetSceneItemList", json!({"sceneName": SCENE_SOURCE}))
        .ok()?;
    items["sceneItems"]
        .as_array()?
        .iter()
        .find(|it| it["sourceName"].as_str() == Some(DISPLAY_SOURCE))
        .and_then(|it| it["sceneItemId"].as_i64())
}

/// 按屏幕采集源实际出图尺寸（`GetSceneItemTransform.sourceWidth/sourceHeight`）自适应 OBS 画布，
/// 避免 DPI 缩放等原因导致 Tauri 枚举尺寸与实际采集分辨率不一致时画面被裁切/留黑边。
fn adapt_canvas_to_display(client: &mut ObsClient, warnings: &mut Vec<String>) {
    let Some(item_id) = display_scene_item_id(client) else {
        return;
    };
    // 应用 monitor_id 后先等 OBS 出帧。
    thread::sleep(Duration::from_millis(350));
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut dims: Option<(u32, u32)> = None;
    loop {
        if let Ok(v) = client.request(
            "GetSceneItemTransform",
            json!({"sceneName": SCENE_SOURCE, "sceneItemId": item_id}),
        ) {
            let t = &v["sceneItemTransform"];
            let w = t["sourceWidth"].as_f64().unwrap_or(0.0).round() as u32;
            let h = t["sourceHeight"].as_f64().unwrap_or(0.0).round() as u32;
            // 编码器要求偶数尺寸。
            if w >= 320 && h >= 180 {
                dims = Some((w & !1, h & !1));
                break;
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    let Some((w, h)) = dims else {
        return;
    };
    let mut fps_num = 30u64;
    let mut fps_den = 1u64;
    if let Ok(v) = client.request("GetVideoSettings", json!({})) {
        let bw = v["baseWidth"].as_u64().unwrap_or(0);
        let bh = v["baseHeight"].as_u64().unwrap_or(0);
        let ow = v["outputWidth"].as_u64().unwrap_or(0);
        let oh = v["outputHeight"].as_u64().unwrap_or(0);
        if bw == w as u64 && bh == h as u64 && ow == w as u64 && oh == h as u64 {
            return;
        }
        fps_num = v["fpsNumerator"].as_u64().filter(|n| *n > 0).unwrap_or(30);
        fps_den = v["fpsDenominator"].as_u64().filter(|n| *n > 0).unwrap_or(1);
    }
    // obs-websocket 5.7 实测：SetVideoSettings 的字段必须平铺在 requestData 顶层；
    // 包在 videoSettings 里会被 OBS 以 300「You must specify at least one video-changing pair.」拒绝。
    match client.request(
        "SetVideoSettings",
        json!({
            "baseWidth": w,
            "baseHeight": h,
            "outputWidth": w,
            "outputHeight": h,
            "fpsNumerator": fps_num,
            "fpsDenominator": fps_den
        }),
    ) {
        Ok(_) => warnings.push(format!("已按屏幕采集实际分辨率 {w}×{h} 调整 OBS 画布")),
        Err(e) => warnings.push(format!(
            "按屏幕采集实际分辨率 {w}×{h} 调整 OBS 画布失败：{e}"
        )),
    }
}

fn apply_input_settings(
    client: &mut ObsClient,
    monitor: &MonitorInfo,
    camera: &CameraInfo,
    warnings: &mut Vec<String>,
) {
    apply_display_monitor(client, monitor, warnings);
    adapt_canvas_to_display(client, warnings);
    calibrate_camera_input(client, camera, warnings);
}

/// 供 apply_input_settings 的调用方读取当前输入名称（避免硬编码散落）。
fn scene_input_names() -> [&'static str; 2] {
    [DISPLAY_SOURCE, CAMERA_SOURCE]
}

/// 连接 OBS 时等待 WebSocket 就绪：仅在瞬时错误（握手关闭/超时/207 等）时按预算重试；
/// 鉴权失败、密码缺失、版本过旧等业务错误立即原样返回，不重试。
fn connect_obs_ready(
    port: u16,
    password: Option<&str>,
    timeout: Duration,
    policy: RetryPolicy,
) -> R<ObsClient> {
    let started = Instant::now();
    let budget = Duration::from_millis(policy.budget_ms);
    let mut delay = policy.initial_ms.max(1);
    let mut attempts: u32 = 0;
    loop {
        attempts += 1;
        match ObsClient::connect_with_policy(port, password, timeout, policy) {
            Ok(client) => return Ok(client),
            Err(e) => {
                let elapsed = started.elapsed();
                if !is_transient_connect_error(&e) {
                    return Err(e);
                }
                if elapsed >= budget {
                    return Err(format!(
                        "{e}（连接 OBS 共尝试 {attempts} 次，等待 {} ms 后仍未就绪）",
                        elapsed.as_millis()
                    ));
                }
                let wait = (budget - elapsed).min(Duration::from_millis(delay));
                thread::sleep(wait);
                delay = (delay.saturating_mul(2)).min(policy.max_ms);
            }
        }
    }
}

fn ensure_connected_locked(
    inner: &mut Inner,
    cfg: &ObsConfig,
    monitor: &MonitorInfo,
    camera: &CameraInfo,
    session_dir: &Path,
) -> R<Vec<String>> {
    let _ = scene_input_names();
    let install = detect_install(None);
    inner.install = Some(install.clone());
    inner.install_at = Some(Instant::now());
    if !install.installed {
        return Err(
            "未安装 OBS Studio：请点击“下载 OBS”安装官方版本后重试（不会退回旧的内置 FFmpeg 录制）"
                .into(),
        );
    }
    if let Some(major) = install.version.as_deref().and_then(version_major)
        && major < 28
    {
        return Err(format!(
            "OBS 版本过旧（{}）：需要 OBS 28 及以上，推荐 31+（支持 SetRecordDirectory 与 SplitRecordFile）",
            install.version.as_deref().unwrap_or("未知")
        ));
    }
    let obs_root = appdata_obs_dir()?;
    let plan = ProfilePlan::new(monitor, camera, session_dir);
    write_profile_and_scene(&obs_root, &plan)?;
    let running_now = obs_running();
    let ws = ensure_ws_settings(&obs_root, running_now)?;
    let port = ws.settings.port.ok_or("未能确定 OBS WebSocket 端口")?;
    let mut warnings: Vec<String> = Vec::new();
    if ws.changed {
        warnings.push(
            "已备份 OBS 全局配置并启用本机 WebSocket（仅写 [OBSWebSocket] 段：随机端口 + 随机密码）"
                .into(),
        );
    }
    if !running_now {
        launch_obs(&install)?;
        if !wait_port(port, Duration::from_secs(30)) {
            inner.install = Some(detect_install(None));
            inner.install_at = Some(Instant::now());
            return Err(
                "已启动 OBS，但 WebSocket 端口在 30 秒内未就绪：请查看 OBS 是否正常启动（或被弹窗拦截）后重试"
                    .into(),
            );
        }
    }
    inner.client = None;
    let mut client = connect_obs_ready(
        port,
        ws.settings.password.as_deref(),
        Duration::from_secs(5),
        READY_RETRY,
    )?;
    let connect_attempts = client.get_version_attempts;
    let profiles = client.request_ready("GetProfileList", json!({}))?;
    let current_profile = profiles["currentProfileName"].as_str().unwrap_or("");
    if current_profile != PROFILE_NAME {
        return Err(format!(
            "OBS 当前使用配置“{current_profile}”，不是专属配置 {PROFILE_NAME}：请退出 OBS 后由中枢重新启动，避免覆盖你原有的场景与配置"
        ));
    }
    let collections = client.request_ready("GetSceneCollectionList", json!({}))?;
    let current_scene = collections["currentSceneCollectionName"]
        .as_str()
        .unwrap_or("");
    if current_scene != SCENE_NAME {
        client
            .request_ready(
                "SetCurrentSceneCollection",
                json!({"sceneCollectionName": SCENE_NAME}),
            )
            .map_err(|e| format!("无法切换到专属场景集合 {SCENE_NAME}：{e}"))?;
        thread::sleep(Duration::from_millis(500));
    }
    let scenes = client.request_ready("GetSceneList", json!({}))?;
    let has_scene = scenes["scenes"].as_array().is_some_and(|arr| {
        arr.iter()
            .any(|s| s["sceneName"].as_str() == Some(SCENE_SOURCE))
    });
    if !has_scene {
        return Err(format!(
            "OBS 专属场景集合 {SCENE_NAME} 中未找到场景「{SCENE_SOURCE}」：请重试；若仍失败请检查 OBS 是否加载了中枢生成的场景文件"
        ));
    }
    let items = client.request_ready("GetSceneItemList", json!({"sceneName": SCENE_SOURCE}))?;
    let names: Vec<String> = items["sceneItems"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|i| i["sourceName"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if !names.iter().any(|n| n == DISPLAY_SOURCE) || !names.iter().any(|n| n == CAMERA_SOURCE) {
        return Err(format!(
            "OBS 专属场景缺少显示器采集或摄像头源（当前源：{}）。请重试生成专属场景",
            if names.is_empty() {
                "无".to_string()
            } else {
                names.join("、")
            }
        ));
    }
    if cfg.segment_min < cfg.duration_min && !client.has_request("SplitRecordFile") {
        return Err(format!(
            "当前 OBS WebSocket（{}）不支持 SplitRecordFile（需要 5.5+），无法自动分段：请升级 OBS Studio，或把分段间隔设为不小于总时长",
            if client.websocket_version.is_empty() {
                "未知版本"
            } else {
                &client.websocket_version
            }
        ));
    }
    apply_input_settings(&mut client, monitor, camera, &mut warnings);
    inner.split_supported = Some(client.has_request("SplitRecordFile"));
    inner.obs_version_connected = Some(client.obs_version.clone());
    inner.ws_version_connected = Some(client.websocket_version.clone());
    inner.ws_port = Some(port);
    inner.connect_attempts = Some(connect_attempts);
    inner.client = Some(client);
    inner.running_at = Some((Instant::now(), true));
    inner.install = Some(ObsInstall {
        installed: true,
        path: install.path.clone(),
        version: install.version.clone(),
        source: install.source.clone(),
        error: None,
    });
    Ok(warnings)
}

fn grab_frame(client: &mut ObsClient, source: &str) -> R<String> {
    let r = client.request_ready(
        "GetSourceScreenshot",
        json!({
            "sourceName": source,
            "imageFormat": "jpg",
            "imageWidth": 640,
            "imageCompression": -1
        }),
    )?;
    let img = r["imageData"].as_str().unwrap_or("");
    if img.is_empty() || !img.starts_with("data:image") {
        return Err("OBS 未返回有效预览画面".into());
    }
    Ok(img.to_string())
}

fn dir_names_lower(dir: &Path) -> BTreeSet<String> {
    dir_lower_names(dir)
}

fn find_new_file(dir: &Path, before: &BTreeSet<String>) -> Option<PathBuf> {
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    let rd = fs::read_dir(dir).ok()?;
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        if name.starts_with('.')
            || lower == "recording-obs.json"
            || lower == "recording-session.json"
        {
            continue;
        }
        if before.contains(&lower) {
            continue;
        }
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let mtime = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        candidates.push((mtime, path));
    }
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn wait_new_file(before: &BTreeSet<String>, dir: &Path, timeout: Duration) -> Option<PathBuf> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(p) = find_new_file(dir, before) {
            return Some(p);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(180));
    }
}

fn wait_file_exists(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if path.is_file() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

fn wait_file_stable(path: &Path, timeout: Duration) -> u64 {
    let deadline = Instant::now() + timeout;
    let mut last = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    loop {
        thread::sleep(Duration::from_millis(250));
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        // 必须等到“非 0 且两次读数相同”才算稳定：OBS 停止录制后还要 flush 编码器并写 mp4 moov，
        // 这期间文件可能是 0 字节或仍在增长，过早重命名会把 0 字节/不完整文件当成品。
        if (len > 0 && len == last) || Instant::now() >= deadline {
            return len;
        }
        last = len;
    }
}

fn rename_with_retry(src: &Path, dst: &Path, timeout: Duration) -> R<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "重命名失败（{} → {}）：{e}",
                        src.display(),
                        dst.display()
                    ));
                }
                thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

fn final_name_for(dir: &Path, start_ms: u64, end_ms: u64, label: &str, test: bool) -> String {
    let full = format_recording_name(
        &local_wall_time(start_ms),
        &local_wall_time(end_ms),
        label,
        test,
    );
    let stem = full.strip_suffix(".mp4").unwrap_or(&full);
    unique_file_name(dir, stem)
}

fn wait_record_active(client: &mut ObsClient, timeout: Duration) -> R<bool> {
    if let Some(ev) = client.wait_event(
        "RecordStateChanged",
        timeout.min(Duration::from_millis(1500)),
    ) {
        let d = &ev["d"]["eventData"];
        if d["outputActive"].as_bool() == Some(true)
            || d["outputState"]
                .as_str()
                .is_some_and(|s| s.contains("STARTED"))
        {
            return Ok(true);
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        let st = client.request("GetRecordStatus", json!({}))?;
        if st["outputActive"].as_bool() == Some(true) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn test_record(
    client: &mut ObsClient,
    test_dir: &Path,
    label: &str,
    seconds: u64,
) -> R<TestClipInfo> {
    fs::create_dir_all(test_dir)
        .map_err(|e| format!("无法创建测试短片目录 {}：{e}", test_dir.display()))?;
    client.request(
        "SetRecordDirectory",
        json!({"recordDirectory": test_dir.to_string_lossy()}),
    )?;
    let before = dir_lower_names(test_dir);
    client.request_timeout("StartRecord", json!({}), Duration::from_secs(15))?;
    if !wait_record_active(client, Duration::from_secs(6))? {
        let _ = client.request_timeout("StopRecord", json!({}), Duration::from_secs(20));
        return Err("OBS 未进入录制状态，测试短片未生成".into());
    }
    let rec_start = now_ms();
    let temp = match wait_new_file(&before, test_dir, Duration::from_secs(8)) {
        Some(p) => p,
        None => {
            let _ = client.request_timeout("StopRecord", json!({}), Duration::from_secs(20));
            return Err(format!(
                "OBS 未在 {} 生成录制文件：请检查 OBS 录制输出设置",
                test_dir.display()
            ));
        }
    };
    thread::sleep(Duration::from_millis(seconds * 1000));
    let stop_data = match client.request_timeout("StopRecord", json!({}), Duration::from_secs(30)) {
        Ok(v) => v,
        Err(e) => {
            return Err(format!(
                "停止测试录制失败：{e}；临时文件保留在 {}",
                temp.display()
            ));
        }
    };
    let ended = now_ms();
    let out_path = stop_data["outputPath"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let src = match out_path.filter(|p| p.is_file()) {
        Some(p) => p,
        None => {
            if wait_file_exists(&temp, Duration::from_secs(4)) {
                temp.clone()
            } else {
                return Err(format!(
                    "OBS 停止后未找到测试短片文件（临时文件 {} 不存在）",
                    temp.display()
                ));
            }
        }
    };
    let bytes_wait = wait_file_stable(&src, Duration::from_secs(4));
    if bytes_wait == 0 {
        return Err("测试短片为 0 字节：请检查 OBS 录制输出设置（格式/编码器）".into());
    }
    let final_name = final_name_for(test_dir, rec_start, ended, label, true);
    let final_path = test_dir.join(&final_name);
    rename_with_retry(&src, &final_path, Duration::from_secs(4))?;
    let bytes = fs::metadata(&final_path)
        .map(|m| m.len())
        .unwrap_or(bytes_wait);
    Ok(TestClipInfo {
        path: final_path.to_string_lossy().to_string(),
        file_name: final_name,
        bytes,
        started_ms: rec_start,
        ended_ms: ended,
    })
}

fn start_formal_record(
    client: &mut ObsClient,
    session_dir: &Path,
    before: &BTreeSet<String>,
) -> R<(u64, PathBuf)> {
    client.request(
        "SetRecordDirectory",
        json!({"recordDirectory": session_dir.to_string_lossy()}),
    )?;
    client.request_timeout("StartRecord", json!({}), Duration::from_secs(15))?;
    if !wait_record_active(client, Duration::from_secs(8))? {
        let _ = client.request_timeout("StopRecord", json!({}), Duration::from_secs(20));
        return Err("OBS 未进入录制状态，正式录制未开始".into());
    }
    let started_ms = now_ms();
    match wait_new_file(before, session_dir, Duration::from_secs(8)) {
        Some(p) => Ok((started_ms, p)),
        None => {
            let _ = client.request_timeout("StopRecord", json!({}), Duration::from_secs(20));
            Err(format!(
                "未检测到 OBS 在 {} 生成录制文件，已停止本次录制；请检查 OBS 录制输出设置",
                session_dir.display()
            ))
        }
    }
}

fn split_locked(inner: &mut Inner, now: u64) -> R<()> {
    if inner.session.phase != "recording" {
        return Ok(());
    }
    if inner.session.split_supported == Some(false) {
        return Err(
            "当前 OBS WebSocket 不支持 SplitRecordFile（需要 5.5+），本次录制无法自动分段".into(),
        );
    }
    let session_dir = inner
        .session
        .session_dir
        .clone()
        .ok_or("缺少本场录像目录")?;
    let old_temp = inner.session.current_temp.clone();
    let old_start = inner.session.segment_started_ms.unwrap_or(now);
    let old_index = inner.session.segment_index;
    let label = inner.session.label.clone();
    let before = dir_names_lower(&session_dir);
    let split_res = match inner.client.as_mut() {
        Some(c) => c.request_timeout("SplitRecordFile", json!({}), Duration::from_secs(15)),
        None => Err("OBS WebSocket 连接已断开".into()),
    };
    if let Err(e) = split_res {
        if e.contains("不支持请求 SplitRecordFile") {
            inner.session.split_supported = Some(false);
        } else {
            // 避免每个 tick 风暴式重试：本段内等下一个间隔再试
            inner.session.segment_started_ms = Some(now_ms());
        }
        return Err(e);
    }
    let Some(new_temp) = wait_new_file(&before, &session_dir, Duration::from_secs(15)) else {
        inner.session.segment_started_ms = Some(now_ms());
        return Err("分段后未检测到新的录制文件（旧段临时文件已保留，请查看本场目录）".into());
    };
    let end_ms = now_ms();
    if let Some(temp) = old_temp {
        let final_name = final_name_for(&session_dir, old_start, end_ms, &label, false);
        let final_path = session_dir.join(&final_name);
        match rename_with_retry(&temp, &final_path, Duration::from_secs(4)) {
            Ok(()) => {
                let bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
                if let Some(seg) = inner
                    .session
                    .segments
                    .iter_mut()
                    .rev()
                    .find(|s| s.status == "recording" && s.index == old_index)
                {
                    seg.end_ms = Some(end_ms);
                    seg.file_name = Some(final_name);
                    seg.final_path = Some(final_path.to_string_lossy().to_string());
                    seg.bytes = Some(bytes);
                    seg.status = "finalized".into();
                }
            }
            Err(e) => {
                if let Some(seg) = inner
                    .session
                    .segments
                    .iter_mut()
                    .rev()
                    .find(|s| s.status == "recording" && s.index == old_index)
                {
                    seg.end_ms = Some(end_ms);
                    seg.status = "rename_failed".into();
                }
                note_segment_anomaly(
                    &mut inner.session,
                    old_index,
                    format!(
                        "第 {old_index} 段重命名失败：{e}；临时文件保留在 {}",
                        temp.display()
                    ),
                    now_ms(),
                );
            }
        }
    }
    let new_index = old_index + 1;
    inner.session.segment_index = new_index;
    inner.session.segment_started_ms = Some(end_ms);
    inner.session.current_temp = Some(new_temp.clone());
    inner.session.segments.push(SegmentRecord {
        index: new_index,
        start_ms: end_ms,
        end_ms: None,
        temp_path: Some(new_temp.to_string_lossy().to_string()),
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    });
    clear_split_failure_alert(&mut inner.session);
    let _ = write_manifest(&inner.session);
    Ok(())
}

fn stop_locked(inner: &mut Inner, _trigger: &str) -> R<()> {
    if inner.session.phase != "recording" {
        return Err("当前没有正在进行的正式录制".into());
    }
    inner.session.phase = "stopping".into();
    clear_obs_lost(&mut inner.session);
    let session_dir = inner
        .session
        .session_dir
        .clone()
        .ok_or("缺少本场录像目录")?;
    let seg_index = inner.session.segment_index;
    let seg_start = inner.session.segment_started_ms.unwrap_or_else(now_ms);
    let current_temp = inner.session.current_temp.clone();
    let label = inner.session.label.clone();
    let stop_res: R<Option<PathBuf>> = match inner.client.as_mut() {
        Some(client) => {
            match client.request_timeout("StopRecord", json!({}), Duration::from_secs(60)) {
                Ok(data) => {
                    let p = data["outputPath"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from);
                    Ok(p)
                }
                Err(e) => Err(e),
            }
        }
        None => Err("OBS WebSocket 连接已断开".into()),
    };
    let end_ms = now_ms();
    let mut warnings: Vec<String> = Vec::new();
    let (src_opt, stop_err): (Option<PathBuf>, Option<String>) = match stop_res {
        Ok(out) => (
            out.filter(|p| p.is_file())
                .or_else(|| current_temp.clone().filter(|p| p.is_file())),
            None,
        ),
        Err(e) => {
            warnings.push(format!("OBS 停止录制请求异常：{e}"));
            (current_temp.clone().filter(|p| p.is_file()), Some(e))
        }
    };
    let Some(src) = src_opt else {
        let msg = format!(
            "结束录制失败：{}；未找到可恢复的临时文件{}",
            stop_err
                .clone()
                .unwrap_or_else(|| "OBS 未返回输出文件".into()),
            current_temp
                .as_ref()
                .map(|p| format!("（原临时文件：{}）", p.display()))
                .unwrap_or_default()
        );
        if let Some(seg) = inner
            .session
            .segments
            .iter_mut()
            .rev()
            .find(|s| s.status == "recording" && s.index == seg_index)
        {
            seg.end_ms = Some(end_ms);
            seg.status = "interrupted".into();
        }
        inner.session.phase = "error".into();
        inner.session.error = Some(msg.clone());
        inner.session.ended_ms = Some(end_ms);
        inner.session.current_temp = None;
        inner.session.segment_started_ms = None;
        inner.timer_generation = inner.timer_generation.wrapping_add(1);
        inner.timer_running = false;
        let _ = write_manifest(&inner.session);
        return Err(msg);
    };
    let _ = wait_file_exists(&src, Duration::from_secs(4));
    let bytes_wait = wait_file_stable(&src, Duration::from_secs(4));
    let final_name = final_name_for(&session_dir, seg_start, end_ms, &label, false);
    let final_path = session_dir.join(&final_name);
    match rename_with_retry(&src, &final_path, Duration::from_secs(5)) {
        Ok(()) => {
            let bytes = fs::metadata(&final_path)
                .map(|m| m.len())
                .unwrap_or(bytes_wait);
            if let Some(seg) = inner
                .session
                .segments
                .iter_mut()
                .rev()
                .find(|s| s.index == seg_index)
            {
                seg.end_ms = Some(end_ms);
                seg.file_name = Some(final_name.clone());
                seg.final_path = Some(final_path.to_string_lossy().to_string());
                seg.bytes = Some(bytes);
                seg.status = "finalized".into();
            }
            inner.session.phase = "stopped".into();
            inner.session.error = None;
            inner.session.warnings.append(&mut warnings);
            inner.session.ended_ms = Some(end_ms);
            inner.session.current_temp = None;
            inner.session.segment_started_ms = None;
            inner.session.last_saved = inner
                .session
                .segments
                .iter()
                .filter_map(|s| s.final_path.clone())
                .collect();
            inner.timer_generation = inner.timer_generation.wrapping_add(1);
            inner.timer_running = false;
            let _ = write_manifest(&inner.session);
            Ok(())
        }
        Err(e) => {
            let msg = format!(
                "录制已停止，但重命名封存失败：{e}；临时文件保留在 {}（未删除）",
                src.display()
            );
            if let Some(seg) = inner
                .session
                .segments
                .iter_mut()
                .rev()
                .find(|s| s.index == seg_index)
            {
                seg.end_ms = Some(end_ms);
                seg.status = "rename_failed".into();
            }
            inner.session.phase = "error".into();
            inner.session.error = Some(msg);
            inner.session.warnings.append(&mut warnings);
            inner.session.ended_ms = Some(end_ms);
            inner.session.current_temp = Some(src);
            inner.session.segment_started_ms = None;
            inner.timer_generation = inner.timer_generation.wrapping_add(1);
            inner.timer_running = false;
            let _ = write_manifest(&inner.session);
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Liveness {
    Active,
    Inactive,
    Lost(String),
}

/// 把一次 GetRecordStatus 查询结果分类：只有收到明确的 outputActive=false 才算已停止；
/// 查询报错一律视为失联，不得当成停录。
fn classify_liveness(result: R<Value>) -> Liveness {
    match result {
        Ok(v) => {
            if v["outputActive"].as_bool() == Some(true) {
                Liveness::Active
            } else {
                Liveness::Inactive
            }
        }
        Err(e) => Liveness::Lost(e),
    }
}

/// 应用一次存活查询结果；返回 false 表示计时线程应结束（仅在明确观测到 OBS 已停止录制时）。
/// 查询失败（Lost）只标记失联，保持 phase=recording 与计时线程，不自动停录、不伪造状态。
fn apply_liveness(inner: &mut Inner, liveness: Liveness, now: u64) -> bool {
    match liveness {
        Liveness::Active => {
            let was_lost = inner.session.obs_lost;
            clear_obs_lost(&mut inner.session);
            if was_lost {
                let _ = write_manifest(&inner.session);
            }
            true
        }
        Liveness::Lost(err) => {
            let was_lost = inner.session.obs_lost;
            mark_obs_lost(&mut inner.session, &err, now);
            if !was_lost {
                let _ = write_manifest(&inner.session);
            }
            true
        }
        Liveness::Inactive => {
            let now2 = now_ms();
            if let Some(seg) = inner
                .session
                .segments
                .iter_mut()
                .rev()
                .find(|s| s.status == "recording")
            {
                seg.end_ms = Some(now2);
                seg.status = "interrupted".into();
            }
            inner.session.phase = "error".into();
            inner.session.error = Some(
                "录制中断：OBS 已停止录制（OBS 明确返回 outputActive=false）；已保留可恢复的临时文件与 recording-session.json"
                    .into(),
            );
            inner.session.ended_ms = Some(now2);
            inner.session.segment_started_ms = None;
            inner.session.current_temp = None;
            clear_obs_lost(&mut inner.session);
            inner.timer_generation = inner.timer_generation.wrapping_add(1);
            inner.timer_running = false;
            let _ = write_manifest(&inner.session);
            false
        }
    }
}

fn obs_tick(state: &ObsState, generation: u64) -> bool {
    let Ok(mut inner) = state.0.lock() else {
        return false;
    };
    if inner.timer_generation != generation {
        return false;
    }
    if inner.session.phase != "recording" {
        inner.timer_running = false;
        return false;
    }
    let now = now_ms();
    let started = inner.session.started_ms.unwrap_or(now);
    let duration_ms = inner.session.duration_min as u64 * 60_000;
    let liveness_slot = now / 2000;
    if inner.last_liveness_tick != liveness_slot {
        inner.last_liveness_tick = liveness_slot;
        let status = match inner.client.as_mut() {
            Some(c) => c.request("GetRecordStatus", json!({})),
            None => Err("OBS WebSocket 未连接".to_string()),
        };
        if let Ok(st) = &status {
            inner.session.record_bytes = st["outputBytes"].as_u64();
            inner.session.record_duration_ms = st["outputDuration"].as_u64();
        }
        let liveness = classify_liveness(status);
        if !apply_liveness(&mut inner, liveness, now_ms()) {
            return false;
        }
        if inner.session.obs_lost {
            // 失联：不自动停录、不触发分段/到点停止，继续计时等待恢复
            return true;
        }
    }
    if now.saturating_sub(started) >= duration_ms {
        let _ = stop_locked(&mut inner, "总时长到点");
        return false;
    }
    let seg_ms = inner.session.segment_min as u64 * 60_000;
    let seg_start = inner.session.segment_started_ms.unwrap_or(started);
    let alert_due = inner.session.split_retry_at_ms.is_some_and(|at| now >= at)
        && inner
            .session
            .split_alert
            .as_ref()
            .is_some_and(|a| a.kind == "split_failed");
    if inner.session.split_supported != Some(false)
        && inner.session.segment_min < inner.session.duration_min
        && (now.saturating_sub(seg_start) >= seg_ms || alert_due)
        && let Err(e) = split_locked(&mut inner, now)
    {
        note_split_failure(&mut inner.session, &e, now_ms());
        let _ = write_manifest(&inner.session);
    }
    true
}

// ---------------------------------------------------------------------------
// 十、Tauri 命令入口（op 分发）
// ---------------------------------------------------------------------------

fn op_save_config(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if matches!(
            inner.session.phase.as_str(),
            "recording" | "stopping" | "testing" | "starting"
        ) {
            return Err("正在录制或测试中，录制参数已锁定，不能保存修改".into());
        }
        let (cfg, session_dir, _root) = config_and_dirs(&mut inner, args)?;
        let path = write_config(&session_dir, &cfg)?;
        inner.config = Some(cfg);
        inner.config_path = Some(path.to_string_lossy().to_string());
        inner.config_error = None;
        inner.paths_cache = None;
    }
    build_snapshot(app, args, false)
}

fn op_prepare(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let mut inner = lock_state(&state)?;
    if matches!(
        inner.session.phase.as_str(),
        "recording" | "stopping" | "testing" | "starting"
    ) {
        return Err("正在录制或测试中，不能重新生成 OBS 配置".into());
    }
    let contest_name = args["contest_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if sanitize_label(&contest_name).is_empty() {
        return Err("未填写赛事名称，无法准备 OBS 专属配置".into());
    }
    let (mut cfg, session_dir, _root) = config_and_dirs(&mut inner, args)?;
    let monitors = enumerate_monitors(app)?;
    let cameras = enumerate_cameras()?;
    inner.monitors = monitors.clone();
    inner.monitors_at = Some(Instant::now());
    inner.devices_error = None;
    inner.cameras = cameras.clone();
    inner.cameras_at = Some(Instant::now());
    inner.camera_error = None;
    let (monitor, camera) = resolve_selection(&cfg, &monitors, &cameras)?;
    cfg.monitor_id = monitor.id.clone();
    cfg.camera_id = camera.id.clone();
    cfg.camera_name = camera.name.clone();
    fs::create_dir_all(&session_dir).map_err(|e| format!("无法创建本场目录：{e}"))?;
    let _ = write_config(&session_dir, &cfg);
    let obs_root = appdata_obs_dir()?;
    let plan = ProfilePlan::new(&monitor, &camera, &session_dir);
    let prep = write_profile_and_scene(&obs_root, &plan)?;
    let running = obs_running();
    let ws = ensure_ws_settings(&obs_root, running)?;
    let mut out = prep;
    out["prepared"] = json!(true);
    out["websocket"] = json!({
        "enabled": ws.settings.enabled,
        "port": ws.settings.port,
        "auth_required": ws.settings.auth_required,
        "changed": ws.changed,
        "backup": ws.backup,
    });
    out["note"] = json!(if ws.changed {
        "已备份 OBS 全局配置并启用本机 WebSocket（随机端口+随机密码）；只写入专属 Profile/场景 CCB-Record，未改动你的原有 Profile/场景。"
    } else {
        "复用 OBS 已有的本机 WebSocket 配置；只写入专属 Profile/场景 CCB-Record，未改动你的原有 Profile/场景。"
    });
    Ok(out)
}

fn op_preview_start(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let first_frame: String;
    {
        let mut inner = lock_state(&state)?;
        if matches!(
            inner.session.phase.as_str(),
            "recording" | "stopping" | "testing" | "starting"
        ) {
            return Err("当前正在录制或测试，不能重新开始预览".into());
        }
        let contest_name = args["contest_name"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        let (mut cfg, session_dir, _root) = config_and_dirs(&mut inner, args)?;
        if sanitize_label(&contest_name).is_empty() {
            return Err("未填写赛事名称，无法开始录像".into());
        }
        let label = if cfg.label_custom {
            validate_label(&cfg.label, &cfg.contest_name)?
        } else {
            validate_label("", &cfg.contest_name)?
        };
        let monitors = enumerate_monitors(app)?;
        let cameras = enumerate_cameras()?;
        inner.monitors = monitors.clone();
        inner.monitors_at = Some(Instant::now());
        inner.devices_error = None;
        inner.cameras = cameras.clone();
        inner.cameras_at = Some(Instant::now());
        inner.camera_error = None;
        let (monitor, camera) = resolve_selection(&cfg, &monitors, &cameras)?;
        let test_dir = session_dir.join(DEFAULT_TEST_DIR);
        probe_write_dir(&session_dir)?;
        fs::create_dir_all(&test_dir)
            .map_err(|e| format!("无法创建测试短片目录 {}：{e}", test_dir.display()))?;
        let free = ccb_capture::free_space(&session_dir)
            .map_err(|e| format!("无法读取保存目录可用空间：{e}"))?;
        let required = required_bytes(cfg.duration_min);
        if free < required {
            return Err(format!(
                "保存目录可用空间不足：预计需要 {:.1} GiB，当前可用 {:.1} GiB（时长 {} 分钟）",
                gib(required),
                gib(free),
                cfg.duration_min
            ));
        }
        cfg.monitor_id = monitor.id.clone();
        cfg.camera_id = camera.id.clone();
        cfg.camera_name = camera.name.clone();
        let cfg_path = write_config(&session_dir, &cfg)?;
        inner.config = Some(cfg.clone());
        inner.config_path = Some(cfg_path.to_string_lossy().to_string());
        inner.config_error = None;
        inner.paths_cache = None;
        let mut warnings =
            ensure_connected_locked(&mut inner, &cfg, &monitor, &camera, &session_dir)?;
        {
            let client = inner.client.as_mut().ok_or("OBS 未连接")?;
            first_frame = grab_frame(client, SCENE_SOURCE)?;
        }
        if cfg.segment_min < cfg.duration_min {
            warnings.push(format!(
                "已启用自动分段：每 {} 分钟一段（依赖 OBS SplitRecordFile）",
                cfg.segment_min
            ));
        } else {
            warnings.push("分段间隔不小于总时长：本次只录一段".into());
        }
        let obs_version = inner.obs_version_connected.clone().unwrap_or_default();
        let ws_version = inner.ws_version_connected.clone().unwrap_or_default();
        inner.session = SessionState {
            phase: "preview".into(),
            session_id: format!("obs-{}", now_ms()),
            contest_id: cfg.contest_id.clone(),
            contest_name: cfg.contest_name.clone(),
            label,
            session_dir: Some(session_dir),
            test_dir: Some(test_dir),
            monitor_id: monitor.id.clone(),
            monitor_label: monitor.label.clone(),
            monitor_index: monitor.index,
            camera_id: camera.id.clone(),
            camera_name: camera.name.clone(),
            duration_min: cfg.duration_min,
            segment_min: cfg.segment_min,
            warnings,
            preview_source: SCENE_SOURCE.into(),
            obs_version,
            obs_websocket_version: ws_version,
            split_supported: inner.split_supported,
            ..SessionState::default()
        };
        inner.last_error = None;
    }
    let mut snap = build_snapshot(app, args, false)?;
    snap["frame"] = json!(first_frame);
    Ok(snap)
}

fn op_preview_frame(app: &AppHandle) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let mut inner = lock_state(&state)?;
    if inner.session.phase != "preview" {
        return Err("当前不在实时预览状态".into());
    }
    let source = if inner.session.preview_source.is_empty() {
        SCENE_SOURCE.to_string()
    } else {
        inner.session.preview_source.clone()
    };
    let frame = match inner.client.as_mut() {
        Some(c) => grab_frame(c, &source)?,
        None => return Err("OBS 未连接或已退出：请点击“重新检测”后重试".into()),
    };
    Ok(json!({"frame": frame, "at_ms": now_ms()}))
}

fn op_preview_stop(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if inner.session.phase == "preview" {
            inner.session.phase = "idle".into();
            inner.session.test_clip = None;
            inner.session.preview_source.clear();
        }
    }
    build_snapshot(app, args, false)
}

fn op_test_start(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if inner.session.phase == "testing" {
            return Err("测试短片正在录制中".into());
        }
        if inner.session.phase != "preview" {
            return Err("请先完成实时预览并确认画面，再开始测试短片".into());
        }
        let session_dir = inner
            .session
            .session_dir
            .clone()
            .ok_or("缺少本场录像目录")?;
        let test_dir = inner
            .session
            .test_dir
            .clone()
            .unwrap_or_else(|| session_dir.join(DEFAULT_TEST_DIR));
        let label = inner.session.label.clone();
        inner.session.phase = "testing".into();
        inner.last_error = None;
        let result = match inner.client.as_mut() {
            Some(client) => test_record(client, &test_dir, &label, TEST_SECONDS),
            None => Err("OBS 未连接：请重新开始预览".into()),
        };
        match result {
            Ok(clip) => {
                inner.session.test_clip = Some(clip);
                inner.session.phase = "tested".into();
                inner
                    .session
                    .warnings
                    .retain(|w| !w.starts_with("测试短片"));
            }
            Err(e) => {
                inner.session.phase = "preview".into();
                inner.last_error = Some(e.clone());
                return Err(e);
            }
        }
    }
    build_snapshot(app, args, false)
}

fn op_test_clip(app: &AppHandle) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let clip = {
        let inner = lock_state(&state)?;
        inner.session.test_clip.clone().ok_or("尚未生成测试短片")?
    };
    let path = PathBuf::from(&clip.path);
    let meta = fs::metadata(&path).map_err(|e| format!("读取测试短片失败：{e}"))?;
    if meta.len() > 64 * 1024 * 1024 {
        return Err("测试短片过大（超过 64 MiB），请用“用系统播放器打开”回放".into());
    }
    let data = fs::read(&path).map_err(|e| format!("读取测试短片失败：{e}"))?;
    let b64 = base64_encode(&data);
    Ok(json!({
        "path": clip.path,
        "file_name": clip.file_name,
        "bytes": data.len(),
        "mime": "video/mp4",
        "data_url": format!("data:video/mp4;base64,{b64}"),
    }))
}

fn op_record_start(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if matches!(
            inner.session.phase.as_str(),
            "recording" | "stopping" | "starting"
        ) {
            return Err("当前已有正式录制在进行".into());
        }
        if inner.session.phase != "tested" {
            return Err("请先完成 5 秒测试短片并确认回放，再正式开始录制".into());
        }
        let clip = inner
            .session
            .test_clip
            .clone()
            .ok_or("测试短片信息缺失，请先完成测试")?;
        let clip_path = PathBuf::from(&clip.path);
        if !clip_path.is_file() || fs::metadata(&clip_path).map(|m| m.len()).unwrap_or(0) == 0 {
            return Err("测试短片文件缺失或为空，请重新测试后再开始正式录制".into());
        }
        let session_dir = inner
            .session
            .session_dir
            .clone()
            .ok_or("缺少本场录像目录")?;
        probe_write_dir(&session_dir)?;
        let free = ccb_capture::free_space(&session_dir)
            .map_err(|e| format!("无法读取保存目录可用空间：{e}"))?;
        let required = required_bytes(inner.session.duration_min);
        if free < required {
            return Err(format!(
                "保存目录可用空间不足：预计需要 {:.1} GiB，当前可用 {:.1} GiB",
                gib(required),
                gib(free)
            ));
        }
        if inner.client.is_none() {
            return Err("OBS 未连接或已退出：请重新开始预览".into());
        }
        let before = dir_lower_names(&session_dir);
        inner.session.phase = "starting".into();
        inner.session.error = None;
        inner.session.last_saved.clear();
        let started: R<(u64, PathBuf)> = match inner.client.as_mut() {
            Some(client) => start_formal_record(client, &session_dir, &before),
            None => Err("OBS 未连接：请重新开始预览".into()),
        };
        let (started_ms, temp_path) = match started {
            Ok(v) => v,
            Err(e) => {
                inner.session.phase = "tested".into();
                inner.last_error = Some(e.clone());
                return Err(e);
            }
        };
        let obs_ver = inner.obs_version_connected.clone().unwrap_or_default();
        let ws_ver = inner.ws_version_connected.clone().unwrap_or_default();
        let split = inner.split_supported;
        let manifest_path = session_dir.join("recording-session.json");
        clear_split_failure_alert(&mut inner.session);
        inner.session.split_alert = None;
        clear_obs_lost(&mut inner.session);
        inner.session.record_bytes = None;
        inner.session.record_duration_ms = None;
        inner.session.phase = "recording".into();
        inner.session.session_id = format!("obs-{started_ms}");
        inner.session.started_ms = Some(started_ms);
        inner.session.ended_ms = None;
        inner.session.segment_index = 1;
        inner.session.segment_started_ms = Some(started_ms);
        inner.session.current_temp = Some(temp_path.clone());
        inner.session.segments = vec![SegmentRecord {
            index: 1,
            start_ms: started_ms,
            end_ms: None,
            temp_path: Some(temp_path.to_string_lossy().to_string()),
            file_name: None,
            final_path: None,
            bytes: None,
            status: "recording".into(),
        }];
        inner.session.obs_version = obs_ver;
        inner.session.obs_websocket_version = ws_ver;
        inner.session.split_supported = split;
        inner.session.manifest_path = Some(manifest_path.to_string_lossy().to_string());
        inner.last_error = None;
        if let Err(e) = write_manifest(&inner.session) {
            inner
                .session
                .warnings
                .push(format!("写入 recording-session.json 失败：{e}"));
        }
        inner.timer_generation = inner.timer_generation.wrapping_add(1);
        let generation = inner.timer_generation;
        inner.timer_running = true;
        inner.last_liveness_tick = 0;
        let st = state.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(300));
                if !obs_tick(&st, generation) {
                    break;
                }
            }
        });
    }
    build_snapshot(app, args, false)
}

fn op_record_stop(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if inner.session.phase == "stopping" {
            return Err("正在保存，请稍候".into());
        }
        stop_locked(&mut inner, "manual")?;
    }
    build_snapshot(app, args, false)
}

fn op_ack_split_alert(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if ack_split_alert(&mut inner.session) {
            let _ = write_manifest(&inner.session);
        }
    }
    build_snapshot(app, args, false)
}

fn op_reset(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    {
        let mut inner = lock_state(&state)?;
        if matches!(
            inner.session.phase.as_str(),
            "recording" | "stopping" | "testing" | "starting"
        ) {
            return Err("正在录制或测试，不能重置；请先结束录制".into());
        }
        inner.timer_generation = inner.timer_generation.wrapping_add(1);
        inner.timer_running = false;
        inner.session = SessionState::default();
        inner.last_error = None;
    }
    build_snapshot(app, args, false)
}

fn open_official_download() -> R<Value> {
    Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", DOWNLOAD_URL])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("无法打开官方下载页面：{e}"))?;
    Ok(json!({
        "opened": true,
        "url": DOWNLOAD_URL,
        "releases_url": RELEASES_URL,
        "note": "仅打开 obsproject.com 官方下载页；本版本不自动下载/安装 OBS，也不会执行来源不明的文件。"
    }))
}

/// 用 Windows ShellExecuteW 直接打开文件（绕过 cmd `start`，避免二次转义问题）。
/// 本机 .mp4 关联损坏时 ShellExecute 会返回错误码（不弹 cmd 的“无效的注册表值”对话框），
/// 这里把错误连同提示原样返回给前端（可改用中枢内回放）。
#[cfg(windows)]
#[allow(unsafe_code)] // 仅此一处：直接调用 ShellExecuteW（与 connector.rs 的 DPAPI 同样的特许 FFI 做法）
pub fn shell_execute_open(path: &Path) -> R<()> {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> *mut std::ffi::c_void;
    }
    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    let op = wide(std::ffi::OsStr::new("open"));
    let file = wide(path.as_os_str());
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    let code = r as isize;
    if code > 32 {
        Ok(())
    } else {
        let err = std::io::Error::last_os_error();
        Err(format!(
            "系统无法打开 {}（ShellExecute 返回 {code}：{err}）。本机系统播放器关联可能损坏，请在中枢内回放",
            path.display()
        ))
    }
}

fn open_native(path: &Path) -> R<()> {
    if path.is_dir() {
        let arg = path.to_string_lossy().to_string();
        Command::new("explorer")
            .arg(&arg)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("无法打开目录 {}：{e}", arg))?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        shell_execute_open(path)
    }
    #[cfg(not(windows))]
    {
        Err(format!("不支持在当前系统打开 {}", path.display()))
    }
}

fn op_open_path(app: &AppHandle, args: &Value) -> R<Value> {
    let state = app.state::<ObsState>().inner().clone();
    let path = {
        let inner = lock_state(&state)?;
        let target = args["target"].as_str().unwrap_or("");
        let path: Option<PathBuf> = match target {
            "test_clip" => inner
                .session
                .test_clip
                .as_ref()
                .map(|c| PathBuf::from(&c.path)),
            "session_dir" => inner.session.session_dir.clone(),
            "test_dir" => inner.session.test_dir.clone(),
            _ => {
                let Some(p) = args["path"].as_str().map(PathBuf::from) else {
                    return Err("缺少要打开的路径".into());
                };
                let allowed = inner
                    .session
                    .session_dir
                    .as_ref()
                    .is_some_and(|d| p.starts_with(d));
                if !allowed {
                    return Err("只允许打开本场录像目录内的文件".into());
                }
                Some(p)
            }
        };
        path.ok_or("当前没有可打开的测试短片或录像目录")?
    };
    if !path.exists() {
        return Err(format!("路径不存在：{}", path.display()));
    }
    open_native(&path)?;
    Ok(json!({"opened": true, "path": path.to_string_lossy()}))
}

/// 本地规则诊断（V-P0-11 / §4.9.10）：只根据本机状态与结构化快照给出问题与修复建议，
/// 不上传预览帧/测试视频画面，也不发送任何题目或隐私内容；无模型配置时同样可用。
fn diagnose_snapshot(snap: &Value) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let mut push = |severity: &str, code: &str, title: &str, detail: String, suggestion: &str| {
        items.push(json!({
            "severity": severity,
            "code": code,
            "title": title,
            "detail": detail,
            "suggestion": suggestion,
        }));
    };
    let obs = &snap["obs"];
    let installed = obs["installed"].as_bool() == Some(true);
    if !installed {
        push(
            "error",
            "obs_not_installed",
            "未安装 OBS Studio",
            obs["error"].as_str().map(str::to_owned).unwrap_or_else(|| {
                "未在本机发现 OBS Studio；新录像只走 OBS，不会回退旧 FFmpeg 录制".into()
            }),
            "点击「下载 OBS（官网）」安装官方版本后点「重试检测」",
        );
    } else {
        if obs["version_ok"].as_bool() == Some(false) {
            push(
                "error",
                "obs_version_old",
                "OBS 版本过旧",
                format!(
                    "当前版本 {}，需要 OBS 28+，推荐 31+（WebSocket v5.5+ 支持分段）",
                    obs["version"].as_str().unwrap_or("未知")
                ),
                "升级到 OBS 31 或更高版本后重试检测",
            );
        }
        let state = obs["state"].as_str().unwrap_or("");
        if state == "websocket_disabled" {
            push(
                "error",
                "obs_websocket_disabled",
                "OBS 本机 WebSocket 未启用",
                "OBS 正在运行但 WebSocket 关闭，中枢无法控制录制".into(),
                "退出 OBS 后由中枢用专属配置重启，或在 OBS 设置→WebSocket 中仅开启 127.0.0.1",
            );
        } else if state == "websocket_unresponsive" {
            push(
                "warning",
                "obs_websocket_unresponsive",
                "OBS WebSocket 端口未响应",
                "OBS 状态失联：OBS 正在运行但本机 WebSocket 端口连接超时".into(),
                "确认 OBS 未卡死；点「重试检测」，仍失败则重启 OBS",
            );
        } else if state == "connection_lost" {
            push(
                "error",
                "obs_connection_lost",
                "OBS 状态失联",
                obs["state_text"]
                    .as_str()
                    .unwrap_or("OBS 状态查询失败，正在录制的工作不会被自动停止")
                    .to_string(),
                "等待自动重连恢复；恢复前请勿退出中枢或停止录制，可查看 OBS 是否仍在录制",
            );
        }
        if !obs["connected"].as_bool().unwrap_or(false)
            && state != "websocket_disabled"
            && state != "websocket_unresponsive"
        {
            push(
                "info",
                "obs_not_connected",
                "OBS 尚未连接",
                "开始实时预览时中枢会用专属 Profile/场景启动并连接 OBS".into(),
                "点击「开始实时预览」自动启动；若 OBS 已在别处运行请先退出",
            );
        }
        if obs["split_supported"].as_bool() == Some(false) {
            push(
                "warning",
                "obs_no_split_record_file",
                "当前 OBS 不支持分段请求",
                "WebSocket 版本低于 5.5，缺少 SplitRecordFile；分段到点时会明确报错而不是静默 stop+start".into(),
                "升级 OBS 到 31+，或把分段间隔设为大于等于总时长",
            );
        }
        if let Some(attempts) = obs["connect_attempts"].as_u64()
            && attempts > 1
        {
            push(
                "info",
                "obs_connect_retried",
                "OBS 启动握手已自动重试",
                format!(
                    "OBS 握手后尚未就绪（代码 207），GetVersion 在成功前共尝试 {attempts} 次（含首次），当前已连接"
                ),
                "无需处理；若每次都需多次重试，说明 OBS 启动较慢，可等 OBS 完全启动后再操作",
            );
        }
    }
    if let Some(err) = obs["error"].as_str()
        && !err.trim().is_empty()
        && installed
    {
        push(
            "error",
            "obs_probe_error",
            "OBS 检测异常",
            err.to_string(),
            "查看 OBS 安装路径与版本后点「重试检测」；必要时重新安装官方 OBS",
        );
    }
    if snap["devices_error"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        push(
            "error",
            "monitor_enum_failed",
            "显示器检测失败",
            snap["devices_error"].as_str().unwrap_or("").to_string(),
            "确认系统显示设置可用后点「重试检测」",
        );
    }
    let monitors = snap["monitors"].as_array().map(Vec::len).unwrap_or(0);
    let cfg_monitor = snap["config"]["monitor_id"].as_str().unwrap_or("");
    let monitor_ok = snap["monitors"]
        .as_array()
        .is_some_and(|list| list.iter().any(|m| m["id"].as_str() == Some(cfg_monitor)));
    if monitors == 0 {
        push(
            "error",
            "no_monitor",
            "未检测到显示器",
            "OBS 显示采集需要至少一块可用显示器".into(),
            "检查显示输出后点「重试检测」",
        );
    } else if !cfg_monitor.is_empty() && !monitor_ok {
        push(
            "error",
            "monitor_missing",
            "所选显示器已不存在",
            format!("上次选择的显示器 {} 当前不可用", cfg_monitor),
            "在「显示器」下拉重新选择当前可用显示器",
        );
    }
    if let Some(err) = snap["camera_error"].as_str()
        && !err.trim().is_empty()
    {
        push(
            "warning",
            "camera_enum_error",
            "摄像头检测异常",
            err.to_string(),
            "检查摄像头是否被其他程序占用，拔插后点「重试检测」",
        );
    }
    let cameras = snap["cameras"].as_array().map(Vec::len).unwrap_or(0);
    let cfg_camera = snap["config"]["camera_id"].as_str().unwrap_or("");
    let camera_ok = snap["cameras"]
        .as_array()
        .is_some_and(|list| list.iter().any(|c| c["id"].as_str() == Some(cfg_camera)));
    if cameras == 0 {
        push(
            "error",
            "no_camera",
            "未检测到摄像头",
            "本系统录制要求屏幕全屏 + 摄像头小窗，无摄像头不能开始预览/录制".into(),
            "接入或启用系统内置摄像头后点「重试检测」",
        );
    } else if !cfg_camera.is_empty() && !camera_ok {
        push(
            "error",
            "camera_missing",
            "所选摄像头不可用",
            format!("上次选择的摄像头 {} 当前不存在（不会静默更换）", cfg_camera),
            "在「摄像头」重新选择当前可用设备",
        );
    }
    let paths = &snap["paths"];
    if paths["writable"].as_bool() == Some(false) {
        push(
            "error",
            "record_dir_not_writable",
            "录像目录不可写",
            paths["writable_error"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    paths["session_dir"]
                        .as_str()
                        .unwrap_or("本场录像目录")
                        .to_string()
                }),
            "检查目录权限/磁盘只读状态，或关闭占用该目录的程序后重试",
        );
    }
    if paths["free_ok"].as_bool() == Some(false) {
        push(
            "error",
            "disk_space_low",
            "磁盘剩余空间不足",
            format!(
                "预计需要约 {} 字节，当前可用约 {} 字节",
                paths["required_bytes"].as_u64().unwrap_or(0),
                paths["free_bytes"].as_u64().unwrap_or(0)
            ),
            "清理磁盘空间或缩短总时长/减少分段后重试",
        );
    }
    if let Some(err) = snap["config_error"].as_str()
        && !err.trim().is_empty()
    {
        push(
            "warning",
            "config_read_failed",
            "本场录像配置读取失败",
            format!("已使用默认值继续：{err}"),
            "确认本场配置未被其他程序占用；修改任意设置会自动重新保存",
        );
    }
    if let Some(err) = snap["session"]["error"].as_str()
        && !err.trim().is_empty()
    {
        push(
            "error",
            "session_error",
            "录制会话异常",
            err.to_string(),
            "先结束当前录制/重置会话（保留已封存文件），再走预览→测试片→正式录制",
        );
    }
    let phase = snap["session"]["phase"].as_str().unwrap_or("idle");
    if phase == "tested" {
        let clip = &snap["session"]["test_clip"];
        let bytes = clip["bytes"].as_u64().unwrap_or(0);
        let clip_path = clip["path"].as_str().unwrap_or("");
        if clip_path.is_empty() || bytes == 0 {
            push(
                "error",
                "test_clip_invalid",
                "测试短片缺失或为空",
                format!("测试片 path={clip_path:?} bytes={bytes}；不能据此开始正式录制"),
                "点「重测」重新录制约 5 秒测试片并回放确认",
            );
        }
    }
    let errors = items.iter().filter(|i| i["severity"] == "error").count();
    let warnings = items.iter().filter(|i| i["severity"] == "warning").count();
    let infos = items.len().saturating_sub(errors + warnings);
    let summary = if items.is_empty() {
        "检测通过：未发现阻塞问题".to_string()
    } else {
        format!("严重 {errors} · 警告 {warnings} · 建议 {infos}")
    };
    json!({
        "ok": errors == 0,
        "checked_ms": snap["checked_ms"].as_u64().unwrap_or(0),
        "summary": summary,
        "items": items,
        "privacy": "本地规则诊断，仅使用本机结构化状态/指标；不上传预览帧、测试视频或云端画面。",
    })
}

fn op_diagnose(app: &AppHandle, args: &Value) -> R<Value> {
    let snap = build_snapshot(app, args, false)?;
    Ok(diagnose_snapshot(&snap))
}

/// 录制/测试状态机是否处于活跃阶段（非 idle：预览、测试、测试待确认、开始中、正式录制、收尾保存）。
pub(crate) fn phase_active(phase: &str) -> bool {
    matches!(
        phase,
        "preview" | "testing" | "tested" | "starting" | "recording" | "stopping"
    )
}

pub(crate) fn phase_label(phase: &str) -> &'static str {
    match phase {
        "preview" => "实时预览中",
        "testing" => "正在录测试短片",
        "tested" => "测试短片待确认",
        "starting" => "正在开始录制",
        "recording" => "正式录制中",
        "stopping" => "正在保存",
        _ => "待机",
    }
}

/// 关闭/退出拦截用的状态视图：Idle 可正常退出；Active/Busy 必须拦截。
/// Busy 表示状态锁被录制操作持有（例如 StartRecord/测试片进行中），按录制中处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GuardState {
    Idle,
    Active(String),
    Busy,
}

pub(crate) fn guard_state(app: &AppHandle) -> GuardState {
    let state = app.state::<ObsState>();
    match state.0.try_lock() {
        Ok(inner) => {
            if phase_active(&inner.session.phase) {
                GuardState::Active(inner.session.phase.clone())
            } else {
                GuardState::Idle
            }
        }
        Err(std::sync::TryLockError::WouldBlock) | Err(std::sync::TryLockError::Poisoned(_)) => {
            GuardState::Busy
        }
    }
}

fn operate(app: &AppHandle, op: &str, args: &Value) -> R<Value> {
    match op {
        "status" => build_snapshot(app, args, false),
        "diagnose" => op_diagnose(app, args),
        "refresh" => build_snapshot(app, args, true),
        "download_page" | "open_download" => open_official_download(),
        "save_config" => op_save_config(app, args),
        "prepare" => op_prepare(app, args),
        "preview_start" => op_preview_start(app, args),
        "preview_frame" => op_preview_frame(app),
        "preview_stop" => op_preview_stop(app, args),
        "test_start" => op_test_start(app, args),
        "test_clip" => op_test_clip(app),
        "record_start" => op_record_start(app, args),
        "record_stop" => op_record_stop(app, args),
        "ack_split_alert" => op_ack_split_alert(app, args),
        "reset" => op_reset(app, args),
        "open_path" | "open_folder" => op_open_path(app, args),
        _ => Err(format!("不支持的 OBS 操作：{op}")),
    }
}

#[tauri::command]
pub(crate) async fn obs_op(app: AppHandle, op: String, args: Option<Value>) -> R<Value> {
    let args = args.unwrap_or(Value::Null);
    tauri::async_runtime::spawn_blocking(move || operate(&app, &op, &args))
        .await
        .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------
// 十一、单元测试（命名/配置/Profile/WebSocket v5 协议/会话流程，全部离线可跑）
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "obs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "obs_diagnose_tests.rs"]
mod diagnose_tests;
