//! WeChat input method (WeType) streaming ASR over its own wetap protocol.
//! No login and no installed input method are required: a fresh secp128r1 ECDH
//! handshake yields an anonymous UIN, then Opus-framed PCM is uploaded over one
//! multiplexed WebSocket (`Sec-WebSocket-Protocol: wxws_pb`). Every request and
//! reply is a protobuf tunnel envelope; bodies are AES-256-ECB encrypted and
//! optionally Snappy compressed.
use crate::recording::{Audio, CaptureError, recognize};
use aes::Aes256;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use futures_util::{SinkExt, StreamExt};
use md5::Md5;
use rand::Rng;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{
    Error as WsError, Message, client::IntoClientRequest, http::HeaderValue,
    protocol::WebSocketConfig,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls_with_config};

const HOST: &str = "wetype.weixin.qq.com";
const SIGN_KEY: &str = "zN7rB3bL4pO8jW1o";
const BOOT_KEY: &str = "D4Y5U3Y2M0C0T7N4P1P7O2N6E1I2Y1U6";
const OS_TYPE: &str = "5"; // macOS
const VERSION: &str = "3.0.0(670)";
const SYS_VERSION: &str = "27.0.0";
const PACKAGE_TYPE: &str = "3";
const SCENE: &str = "2";
const CMD_VOICE: &str = "4548";
const TID_DH: u64 = 2_147_483_646;
const TID_UIN: u64 = 2_147_483_645;
/// 16 kHz mono s16le, 20 ms.
const PACKET: usize = 640;
const FRAMES_PER_CHUNK: usize = 5;
const CHUNK_PCM: usize = PACKET * FRAMES_PER_CHUNK;
const MAX_RESULT: usize = 8 * 1024 * 1024;
const FINAL_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const IO_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Network,
    Service,
    Session,
    Protocol,
    NoSpeech,
    Overrun,
    Timeout,
}
impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Network => "识别连接中断，请检查网络",
            Self::Service => "微信输入法识别服务暂不可用",
            Self::Session => "识别会话已过期，请重试",
            Self::Protocol => "无法解析语音服务响应",
            Self::NoSpeech => "没有识别到语音",
            Self::Overrun => "录音已达到缓冲上限",
            Self::Timeout => "等待语音服务超时",
        }
    }
    pub(crate) fn retry(self) -> bool {
        matches!(
            self,
            Self::Network | Self::Service | Self::Session | Self::Timeout
        )
    }
}

impl From<CaptureError> for Failure {
    fn from(error: CaptureError) -> Self {
        match error {
            CaptureError::NoSpeech => Self::NoSpeech,
            CaptureError::Overrun => Self::Overrun,
        }
    }
}

type Result<T> = std::result::Result<T, Failure>;

mod pb {
    pub enum Val {
        Varint(u64),
        Bytes(Vec<u8>),
    }
    pub fn varint(out: &mut Vec<u8>, mut n: u64) {
        while n >= 0x80 {
            out.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }
    pub fn varint_field(field: u64, value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        varint(&mut out, field << 3);
        varint(&mut out, value);
        out
    }
    pub fn bytes_field(field: u64, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        varint(&mut out, field << 3 | 2);
        varint(&mut out, value.len() as u64);
        out.extend_from_slice(value);
        out
    }
    pub fn str_field(field: u64, value: &str) -> Vec<u8> {
        bytes_field(field, value.as_bytes())
    }
    fn read_varint(buf: &[u8], i: &mut usize) -> Option<u64> {
        let (mut value, mut shift) = (0u64, 0u32);
        loop {
            if *i >= buf.len() || shift >= 64 {
                return None;
            }
            let b = buf[*i];
            *i += 1;
            value |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Some(value);
            }
            shift += 7;
        }
    }
    pub fn parse(buf: &[u8]) -> Option<Vec<(u64, Val)>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < buf.len() {
            let tag = read_varint(buf, &mut i)?;
            let field = tag >> 3;
            match tag & 7 {
                0 => out.push((field, Val::Varint(read_varint(buf, &mut i)?))),
                1 | 5 => {
                    i += if tag & 7 == 1 { 8 } else { 4 };
                    if i > buf.len() {
                        return None;
                    }
                }
                2 => {
                    let n = read_varint(buf, &mut i)? as usize;
                    let end = i.checked_add(n)?;
                    if end > buf.len() {
                        return None;
                    }
                    out.push((field, Val::Bytes(buf[i..end].to_vec())));
                    i = end;
                }
                _ => return None,
            }
        }
        Some(out)
    }
    pub fn bytes(fields: &[(u64, Val)], field: u64) -> Option<&[u8]> {
        fields.iter().find_map(|(f, v)| match v {
            Val::Bytes(b) if *f == field => Some(b.as_slice()),
            _ => None,
        })
    }
    pub fn varint_of(fields: &[(u64, Val)], field: u64) -> Option<u64> {
        fields.iter().find_map(|(f, v)| match v {
            Val::Varint(n) if *f == field => Some(*n),
            _ => None,
        })
    }
    pub fn string(fields: &[(u64, Val)], field: u64) -> Option<String> {
        bytes(fields, field).map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

fn hex_upper(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

fn md5_upper(data: &[u8]) -> String {
    hex_upper(&Md5::digest(data))
}

fn sha256_upper(data: &[u8]) -> String {
    hex_upper(&Sha256::digest(data))
}

/// Every Kb-Sign is the uppercase SHA-256 of the joined fields plus the macOS
/// platform key.
fn sign(parts: &[&str]) -> String {
    let mut joined = String::new();
    for part in parts {
        joined.push_str(part);
    }
    joined.push_str(SIGN_KEY);
    sha256_upper(joined.as_bytes())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn rand_lower(n: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..n).map(|_| rng.gen_range(b'a'..=b'z') as char).collect()
}

fn rand_digits(n: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..n).map(|_| rng.gen_range(b'0'..=b'9') as char).collect()
}

fn aes_encrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new_from_slice(key).expect("AES-256 key");
    let pad = 16 - data.len() % 16;
    let mut out = Vec::with_capacity(data.len() + pad);
    out.extend_from_slice(data);
    out.resize(data.len() + pad, pad as u8);
    for block in out.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(block.into());
    }
    out
}

fn aes_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err(Failure::Protocol);
    }
    let cipher = Aes256::new_from_slice(key).map_err(|_| Failure::Protocol)?;
    let mut out = data.to_vec();
    for block in out.as_chunks_mut::<16>().0 {
        cipher.decrypt_block(block.into());
    }
    let pad = usize::from(*out.last().ok_or(Failure::Protocol)?);
    if pad == 0 || pad > 16 || out.len() < pad {
        return Err(Failure::Protocol);
    }
    if out[out.len() - pad..]
        .iter()
        .any(|&b| usize::from(b) != pad)
    {
        return Err(Failure::Protocol);
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

fn compress(data: &[u8]) -> Result<Vec<u8>> {
    snap::raw::Encoder::new()
        .compress_vec(data)
        .map_err(|_| Failure::Protocol)
}

fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    // The WebSocket limit applies to the compressed form only. Check the
    // decoded size before the decoder allocates its output buffer.
    if snap::raw::decompress_len(data).map_err(|_| Failure::Protocol)? > MAX_RESULT {
        return Err(Failure::Protocol);
    }
    snap::raw::Decoder::new()
        .decompress_vec(data)
        .map_err(|_| Failure::Protocol)
}

/// Uncompressed SEC 1 point for the client scalar plus the scalar itself.
fn keypair() -> (u128, String) {
    let mut rng = rand::thread_rng();
    loop {
        let private = rng.gen_range(1..ec::N);
        if let Some((x, y)) = ec::multiply(private, ec::GENERATOR) {
            return (private, format!("04{:032X}{:032X}", x, y));
        }
    }
}

/// `MAC` + zero-padded model to 17 chars + 12 random letters, then the
/// uppercase MD5 of that prefix and the platform key.
fn device_code(model: &str, random: &str) -> String {
    let model = model.chars().take(17).collect::<String>();
    let padded = format!("{}{}", "0".repeat(17 - model.len()), model);
    let prefix = format!("MAC{padded}{random}");
    format!(
        "{prefix}{}",
        md5_upper(format!("{prefix}{SIGN_KEY}").as_bytes())
    )
}

#[cfg(target_os = "macos")]
fn device_model() -> String {
    let mut buf = [0u8; 64];
    let mut size = buf.len();
    let ok = unsafe {
        libc::sysctlbyname(
            c"hw.model".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    if ok && size > 0 && size <= buf.len() {
        let end = buf[..size].iter().position(|&b| b == 0).unwrap_or(size);
        let model = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
        if !model.is_empty() && model.len() <= 17 && model.is_ascii() {
            return model;
        }
    }
    "Mac17,8".into()
}

#[cfg(not(target_os = "macos"))]
fn device_model() -> String {
    "Mac17,8".into()
}

struct Session {
    key: String,
    uin: String,
}
impl Session {
    fn suffix(&self) -> &str {
        &self.key[self.key.len() - 4..]
    }
}

enum Sign<'a> {
    Dh,
    Uin {
        token: &'a str,
    },
    Api {
        cmd: &'a str,
        uin: &'a str,
        suffix: &'a str,
    },
}

fn headers(kind: Sign, task: u64, body: &[u8], compressed: bool) -> Vec<(String, String)> {
    let ts = now_ms().to_string();
    let trace = rand_lower(16);
    let md5 = md5_upper(body);
    let tid = task.to_string();
    let sign = match kind {
        Sign::Dh => sign(&[OS_TYPE, VERSION, SCENE, &ts, &md5, &trace, &tid]),
        Sign::Uin { token } => sign(&[OS_TYPE, VERSION, SCENE, &ts, &md5, token, &trace, &tid]),
        Sign::Api { cmd, uin, .. } => sign(&[
            OS_TYPE, VERSION, SCENE, cmd, "0", &ts, &md5, uin, &trace, &tid,
        ]),
    };
    let mut out: Vec<(String, String)> = Vec::new();
    match kind {
        Sign::Dh => {
            out.push(("Kb-Uin".into(), "0".into()));
            out.push(("Kb-DeviceCodeRestrictionV2".into(), "1".into()));
        }
        Sign::Uin { token } => {
            out.push(("Kb-GenUinToken".into(), token.into()));
            out.push(("Kb-DeviceCodeRestrictionV2".into(), "1".into()));
        }
        Sign::Api { cmd, uin, suffix } => {
            out.push(("Kb-Uin".into(), uin.into()));
            out.push(("Kb-SharedKeySuffix".into(), suffix.into()));
            out.push(("Kb-CmdId".into(), cmd.into()));
            out.push(("Kb-SubCmdId".into(), "0".into()));
        }
    }
    let length = body.len().to_string();
    for (name, value) in [
        ("Kb-OsType", OS_TYPE),
        ("Kb-Version", VERSION),
        ("Kb-SystemVersion", SYS_VERSION),
        ("Kb-PackageType", PACKAGE_TYPE),
        ("Use_DebugNet", "0"),
        ("Kb-TimeStamp", &ts),
        ("Kb-BodyMd5", &md5),
        ("Kb-TraceId", &trace),
        ("Kb-TaskId", &tid),
        ("Kb-Scene", SCENE),
        ("Kb-Sign", &sign),
        ("Content-Length", &length),
        ("Kb-CompressionType", if compressed { "2" } else { "1" }),
        ("Content-Type", "application/octet-stream"),
        ("HOST", HOST),
    ] {
        out.push((name.into(), value.into()));
    }
    out
}

/// One `websocket.WebSocketPbRequest` carrying an HTTP POST.
fn request_frame(task: u64, path: &str, headers: &[(String, String)], body: &[u8]) -> Vec<u8> {
    let mut http = pb::str_field(1, "POST");
    http.extend(pb::str_field(3, path));
    http.extend(pb::str_field(4, ""));
    for (name, value) in headers {
        let mut item = pb::str_field(1, name);
        item.extend(pb::str_field(2, value));
        http.extend(pb::bytes_field(5, &item));
    }
    http.extend(pb::bytes_field(6, body));
    let mut frame = pb::varint_field(1, 0);
    frame.extend(pb::varint_field(2, 0));
    frame.extend(pb::varint_field(3, task));
    frame.extend(pb::bytes_field(5, &http));
    frame
}

struct Reply {
    status: u64,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}
impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_reply(frame: &[u8]) -> Option<(u64, Reply)> {
    let outer = pb::parse(frame)?;
    let seq = pb::varint_of(&outer, 2)?;
    let fields = pb::parse(pb::bytes(&outer, 4)?)?;
    let status = pb::varint_of(&fields, 2).unwrap_or(0);
    let mut headers = Vec::new();
    let mut body = Vec::new();
    for (field, value) in &fields {
        let pb::Val::Bytes(data) = value else {
            continue;
        };
        match field {
            4 => {
                if let Some(kv) = pb::parse(data)
                    && let (Some(k), Some(v)) = (pb::string(&kv, 1), pb::string(&kv, 2))
                {
                    headers.push((k.to_ascii_lowercase(), v));
                }
            }
            5 => body = data.clone(),
            _ => {}
        }
    }
    Some((
        seq,
        Reply {
            status,
            headers,
            body,
        },
    ))
}

fn check(reply: &Reply) -> Result<()> {
    match reply.status {
        200 => Ok(()),
        5004 | 5011 => Err(Failure::Session),
        _ => Err(Failure::Service),
    }
}

fn map_error(error: WsError) -> Failure {
    use tokio_tungstenite::tungstenite::error::ProtocolError;
    match error {
        WsError::Http(response) => match response.status().as_u16() {
            408 | 429 | 500..=599 => Failure::Service,
            _ => Failure::Protocol,
        },
        WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake)
        | WsError::Io(_)
        | WsError::ConnectionClosed
        | WsError::AlreadyClosed
        | WsError::Tls(_) => Failure::Network,
        _ => Failure::Protocol,
    }
}

async fn request<S>(
    ws: &mut WebSocketStream<S>,
    task: u64,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<Reply>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = request_frame(task, path, headers, body);
    timeout(IO_TIMEOUT, ws.send(Message::Binary(frame.into())))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(map_error)?;
    loop {
        let message = timeout(IO_TIMEOUT, ws.next())
            .await
            .map_err(|_| Failure::Timeout)?
            .ok_or(Failure::Network)?
            .map_err(map_error)?;
        match message {
            Message::Binary(data) => {
                if let Some((seq, reply)) = parse_reply(&data)
                    && seq == task
                {
                    return Ok(reply);
                }
            }
            Message::Ping(_) => {
                let _ = ws.flush().await;
            }
            Message::Close(_) => return Err(Failure::Network),
            _ => {}
        }
    }
}

async fn handshake<S>(ws: &mut WebSocketStream<S>) -> Result<Session>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (private, public) = keypair();
    let model = device_model();
    let code = device_code(&model, &rand_lower(12));

    let mut req = pb::str_field(1, &public);
    req.extend(pb::str_field(2, ""));
    req.extend(pb::varint_field(3, 1));
    req.extend(pb::str_field(4, &code));
    req.extend(pb::str_field(7, ""));
    req.extend(pb::str_field(8, &model));
    req.extend(pb::str_field(9, ""));
    let body = aes_encrypt(BOOT_KEY.as_bytes(), &req);
    let head = headers(Sign::Dh, TID_DH, &body, false);
    let reply = request(ws, TID_DH, "/oauth_pubkey_v2", &head, &body).await?;
    check(&reply)?;
    let plain = aes_decrypt(BOOT_KEY.as_bytes(), &reply.body)?;
    let fields = pb::parse(&plain).ok_or(Failure::Protocol)?;
    let server = pb::string(&fields, 2).ok_or(Failure::Protocol)?;
    let token = pb::string(&fields, 4).ok_or(Failure::Protocol)?;
    let key = ec::shared_x(private, &server).ok_or(Failure::Protocol)?;

    let mut req = pb::str_field(1, &code);
    req.extend(pb::str_field(2, &server));
    req.extend(pb::str_field(4, &uuid::Uuid::new_v4().simple().to_string()));
    req.extend(pb::str_field(5, ""));
    let body = aes_encrypt(key.as_bytes(), &req);
    let head = headers(Sign::Uin { token: &token }, TID_UIN, &body, false);
    let reply = request(ws, TID_UIN, "/gen_uin_v2", &head, &body).await?;
    check(&reply)?;
    let plain = aes_decrypt(key.as_bytes(), &reply.body)?;
    let fields = pb::parse(&plain).ok_or(Failure::Protocol)?;
    let uin = pb::varint_of(&fields, 2)
        .filter(|&n| n != 0)
        .ok_or(Failure::Protocol)?;
    Ok(Session {
        key,
        uin: uin.to_string(),
    })
}

struct OpusEncoder {
    encoder: *mut audiopus_sys::OpusEncoder,
    buffer: Vec<u8>,
}
impl OpusEncoder {
    fn new() -> Result<Self> {
        let mut error = 0;
        // OPUS_APPLICATION_VOIP = 2048.
        let encoder = unsafe { audiopus_sys::opus_encoder_create(16000, 1, 2048, &mut error) };
        if encoder.is_null() || error != 0 {
            return Err(Failure::Protocol);
        }
        unsafe {
            audiopus_sys::opus_encoder_ctl(encoder, audiopus_sys::OPUS_SET_BITRATE_REQUEST, 64000);
            audiopus_sys::opus_encoder_ctl(encoder, audiopus_sys::OPUS_SET_VBR_REQUEST, 0);
            audiopus_sys::opus_encoder_ctl(encoder, audiopus_sys::OPUS_SET_COMPLEXITY_REQUEST, 9);
        }
        Ok(Self {
            encoder,
            buffer: vec![0; 4000],
        })
    }
    fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>> {
        let size = unsafe {
            audiopus_sys::opus_encode(
                self.encoder,
                pcm.as_ptr(),
                pcm.len() as i32,
                self.buffer.as_mut_ptr(),
                self.buffer.len() as i32,
            )
        };
        if size <= 0 {
            return Err(Failure::Protocol);
        }
        Ok(self.buffer[..size as usize].to_vec())
    }
}
impl Drop for OpusEncoder {
    fn drop(&mut self) {
        unsafe { audiopus_sys::opus_encoder_destroy(self.encoder) };
    }
}

/// Encode one 20 ms frame; a short tail is zero-padded.
fn encode_frame(encoder: &mut OpusEncoder, pcm: &[u8]) -> Result<Vec<u8>> {
    let mut padded = [0u8; PACKET];
    let n = pcm.len().min(PACKET);
    padded[..n].copy_from_slice(&pcm[..n]);
    let samples: [i16; PACKET / 2] =
        std::array::from_fn(|i| i16::from_le_bytes([padded[2 * i], padded[2 * i + 1]]));
    encoder.encode(&samples)
}

/// Each connection starts at offset zero. Even after capture has ended,
/// replay full chunks first, then one short (possibly empty) tail.
fn next_chunk(audio: &Audio, offset: usize) -> Option<(std::ops::Range<usize>, bool)> {
    if audio.data.len() - offset >= CHUNK_PCM {
        Some((offset..offset + CHUNK_PCM, false))
    } else if audio.done {
        Some((offset..audio.data.len(), true))
    } else {
        None
    }
}

fn build_chunk(total: &mut u64, first: bool, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    if first {
        out.extend_from_slice(b"#!OPUS_RAW_V1");
        out.extend_from_slice(&[2, 1, 0]);
    }
    for frame in frames {
        out.extend_from_slice(&(frame.len() as u16).to_le_bytes());
        out.extend_from_slice(frame);
    }
    *total += out.len() as u64;
    out
}

fn voice_payload(
    voice_id: &str,
    audio: Option<&[u8]>,
    seq: u64,
    total: u64,
    is_end: bool,
) -> Vec<u8> {
    let mut inner = pb::str_field(2, voice_id);
    if let Some(audio) = audio.filter(|a| !a.is_empty()) {
        inner.extend(pb::bytes_field(4, audio));
    }
    inner.extend(pb::varint_field(5, 5));
    if is_end {
        inner.extend(pb::varint_field(6, 1));
    }
    if seq > 0 {
        inner.extend(pb::varint_field(7, seq));
    }
    if total > 0 {
        inner.extend(pb::varint_field(11, total));
    }
    inner.extend(pb::varint_field(24, 1));
    pb::bytes_field(1, &inner)
}

struct Voice<'a> {
    id: &'a str,
    seq: u64,
    total: u64,
    is_end: bool,
}

async fn send_voice<S>(
    sink: &mut S,
    session: &Session,
    task: u64,
    voice: &Voice<'_>,
    audio: Option<&[u8]>,
) -> Result<()>
where
    S: futures_util::Sink<Message, Error = WsError> + Unpin,
{
    let payload = voice_payload(voice.id, audio, voice.seq, voice.total, voice.is_end);
    let (raw, compressed) = if payload.len() >= 301 {
        (compress(&payload)?, true)
    } else {
        (payload, false)
    };
    let body = aes_encrypt(session.key.as_bytes(), &raw);
    let head = headers(
        Sign::Api {
            cmd: CMD_VOICE,
            uin: &session.uin,
            suffix: session.suffix(),
        },
        task,
        &body,
        compressed,
    );
    let frame = request_frame(task, "/api_v2", &head, &body);
    timeout(IO_TIMEOUT, sink.send(Message::Binary(frame.into())))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(map_error)
}

/// `ImeVoiceTranslateResp` → (end_flag, preferred text).
fn parse_result(plain: &[u8]) -> Result<(bool, Option<String>)> {
    let outer = pb::parse(plain).ok_or(Failure::Protocol)?;
    let inner = match pb::bytes(&outer, 1) {
        Some(bytes) => pb::parse(bytes).ok_or(Failure::Protocol)?,
        None => outer,
    };
    let end = pb::varint_of(&inner, 5).unwrap_or(0) == 1;
    let text = pb::string(&inner, 14)
        .filter(|s| !s.is_empty())
        .or_else(|| pb::string(&inner, 4))
        .filter(|s| !s.is_empty());
    Ok((end, text))
}

/// Keep one publisher across retries. Replayed audio initially describes only
/// the start of the sentence. Do not replace a longer draft with that prefix.
struct Updates<F> {
    publish: Option<F>,
    shown: usize,
    catch_up: usize,
    started: Instant,
}
impl<F: FnMut(&str)> Updates<F> {
    fn new(publish: Option<F>) -> Self {
        Self {
            publish,
            shown: 0,
            catch_up: 0,
            started: Instant::now(),
        }
    }
    fn partial(&mut self, text: &str) {
        let Some(publish) = &mut self.publish else {
            return;
        };
        let len = text.chars().count();
        if len < self.catch_up {
            return;
        }
        if self.shown == 0 {
            tracing::debug!(
                first_partial_ms = self.started.elapsed().as_millis() as u64,
                "WeType first partial"
            );
        }
        self.catch_up = 0;
        self.shown = len;
        publish(text);
    }
}

async fn exchange(
    mut socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    audio: &mut Audio,
    rx: &mut Receiver<Vec<u8>>,
    updates: &mut Updates<impl FnMut(&str)>,
) -> Result<String> {
    updates.catch_up = updates.shown;
    let session = audio
        .during(rx, timeout(IO_TIMEOUT, handshake(&mut socket)))
        .await?
        .map_err(|_| Failure::Timeout)??;
    let (mut sink, mut stream) = socket.split();
    let mut encoder = OpusEncoder::new()?;
    let voice_id = rand_digits(25);
    let mut encoded = 0usize;
    let mut frames = Vec::with_capacity(FRAMES_PER_CHUNK);
    let mut seq = 0u64;
    let mut total = 0u64;
    let mut task = 0u64;
    let mut sent_end = false;
    let mut text: Option<String> = None;
    let mut poll_at = tokio::time::Instant::now();
    let mut deadline = tokio::time::Instant::now();
    loop {
        let next = if sent_end {
            None
        } else {
            next_chunk(audio, encoded)
        };
        tokio::select! {
            incoming = stream.next() => {
                let message = incoming.ok_or(Failure::Network)?.map_err(map_error)?;
                match message {
                    Message::Binary(frame) => {
                        let Some((_, reply)) = parse_reply(&frame) else { continue };
                        check(&reply)?;
                        if reply.body.is_empty() { continue; }
                        let plain = aes_decrypt(session.key.as_bytes(), &reply.body)?;
                        let plain = if reply.header("kb-compressiontype") == Some("2") {
                            decompress(&plain)?
                        } else {
                            plain
                        };
                        let (end, next) = parse_result(&plain)?;
                        if let Some(next) = next {
                            if !end && text.as_ref() != Some(&next) { updates.partial(&next); }
                            text = Some(next);
                        }
                        if end {
                            if !sent_end { return Err(Failure::Network); }
                            return text.filter(|t| !t.trim().is_empty()).ok_or(Failure::NoSpeech);
                        }
                    }
                    Message::Ping(_) => {
                        audio.during(rx, timeout(IO_TIMEOUT, sink.flush()))
                            .await?.map_err(|_| Failure::Timeout)?.map_err(map_error)?;
                    }
                    Message::Close(_) => return Err(Failure::Network),
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(poll_at), if sent_end => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(Failure::Timeout);
                }
                task += 1;
                send_voice(
                    &mut sink,
                    &session,
                    task,
                    &Voice { id: &voice_id, seq: 0, total, is_end: true },
                    None,
                ).await?;
                poll_at = tokio::time::Instant::now() + POLL_INTERVAL;
            }
            Some((range, last)) = std::future::ready(next) => {
                encoded = range.end;
                for pcm in audio.data[range].chunks(PACKET) {
                    frames.push(encode_frame(&mut encoder, pcm)?);
                }
                seq += 1;
                let chunk = build_chunk(&mut total, seq == 1, &frames);
                frames.clear();
                task += 1;
                let voice = Voice { id: &voice_id, seq, total, is_end: last };
                audio.during(rx, send_voice(&mut sink, &session, task, &voice, Some(&chunk))).await??;
                if last {
                    sent_end = true;
                    let now = tokio::time::Instant::now();
                    poll_at = now + POLL_INTERVAL;
                    deadline = now + FINAL_TIMEOUT;
                }
            }
            result = audio.next(rx), if !audio.done => result?,
        }
    }
}

async fn connect(
    audio: &mut Audio,
    rx: &mut Receiver<Vec<u8>>,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>> {
    let socket = audio
        .prepare(rx, async {
            TcpStream::connect((HOST, 443))
                .await
                .map_err(|_| Failure::Network)
        })
        .await?;
    socket.set_nodelay(true).map_err(|_| Failure::Network)?;
    let mut req = format!("wss://{HOST}/")
        .into_client_request()
        .map_err(|_| Failure::Protocol)?;
    req.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_static("wxws_pb"),
    );
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_RESULT))
        .max_frame_size(Some(MAX_RESULT));
    let (ws, _) = audio
        .during(
            rx,
            client_async_tls_with_config(req, socket, Some(config), None),
        )
        .await?
        .map_err(map_error)?;
    Ok(ws)
}

pub async fn transcribe(
    rx: Receiver<Vec<u8>>,
    partial: Option<impl FnMut(&str)>,
) -> Result<String> {
    let mut updates = Updates::new(partial);
    recognize(rx, Failure::retry, async |audio, rx| {
        let socket = timeout(Duration::from_secs(10), connect(audio, rx))
            .await
            .map_err(|_| Failure::Timeout)??;
        exchange(socket, audio, rx, &mut updates).await
    })
    .await
}

/// secp128r1 (SEC 2 OID 1.3.132.0.28). Common crypto libraries omit this
/// curve, so the small prime-field arithmetic lives here.
mod ec {
    pub const P: u128 = 0xFFFF_FFFD_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    const A: u128 = 0xFFFF_FFFD_FFFF_FFFF_FFFF_FFFF_FFFF_FFFC;
    pub const N: u128 = 0xFFFF_FFFE_0000_0000_75A3_0D1B_9038_A115;
    pub const GENERATOR: (u128, u128) = (
        0x161F_F752_8B89_9B2D_0C28_607C_A52C_5B86,
        0xCF5A_C839_5BAF_EB13_C02D_A292_DDED_7A83,
    );
    type Point = Option<(u128, u128)>;

    fn wide(a: u128, b: u128) -> (u128, u128) {
        let m = u64::MAX as u128;
        let (a1, a0, b1, b0) = (a >> 64, a & m, b >> 64, b & m);
        let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
        let mid = (p00 >> 64) + (p01 & m) + (p10 & m);
        (
            p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64),
            (p00 & m) | (mid << 64),
        )
    }
    /// p = 2^128 - 2^97 - 1, so 2^128 ≡ 2^97 + 1 (mod p).
    fn mul(x: u128, y: u128) -> u128 {
        let (mut hi, mut lo) = wide(x, y);
        let fold: u128 = (1 << 97) + 1;
        while hi != 0 {
            let (h2, l2) = wide(hi, fold);
            let (sum, carry) = lo.overflowing_add(l2);
            lo = sum;
            hi = h2 + u128::from(carry);
        }
        while lo >= P {
            lo -= P;
        }
        lo
    }
    fn add(x: u128, y: u128) -> u128 {
        let (sum, carry) = x.overflowing_add(y);
        if carry || sum >= P {
            sum.wrapping_sub(P)
        } else {
            sum
        }
    }
    fn sub(x: u128, y: u128) -> u128 {
        if x >= y {
            x - y
        } else {
            x.wrapping_add(P.wrapping_sub(y))
        }
    }
    fn inv(x: u128) -> u128 {
        let (mut result, mut base, mut exp) = (1u128, x % P, P - 2);
        while exp > 0 {
            if exp & 1 == 1 {
                result = mul(result, base);
            }
            base = mul(base, base);
            exp >>= 1;
        }
        result
    }
    fn add_points(p1: Point, p2: Point) -> Point {
        let (Some((x1, y1)), Some((x2, y2))) = (p1, p2) else {
            return p1.or(p2);
        };
        if x1 == x2 && add(y1, y2) == 0 {
            return None;
        }
        let slope = if x1 == x2 && y1 == y2 {
            mul(add(mul(3, mul(x1, x1)), A), inv(mul(2, y1)))
        } else {
            mul(sub(y2, y1), inv(sub(x2, x1)))
        };
        let x3 = sub(sub(mul(slope, slope), x1), x2);
        Some((x3, sub(mul(slope, sub(x1, x3)), y1)))
    }
    pub fn multiply(mut k: u128, point: (u128, u128)) -> Point {
        let (mut result, mut addend) = (None, Some(point));
        while k > 0 {
            if k & 1 == 1 {
                result = add_points(result, addend);
            }
            addend = add_points(addend, addend);
            k >>= 1;
        }
        result
    }
    /// 32-char uppercase hex of the shared point X coordinate, used directly as
    /// the 32-byte AES-256-ECB key.
    pub fn shared_x(private: u128, public: &str) -> Option<String> {
        if public.len() != 66 || !public.starts_with("04") {
            return None;
        }
        let x = u128::from_str_radix(&public[2..34], 16).ok()?;
        let y = u128::from_str_radix(&public[34..], 16).ok()?;
        let (sx, _) = multiply(private, (x, y))?;
        Some(format!("{sx:032X}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ec_generator_and_key_agreement() {
        assert_eq!(ec::multiply(1, ec::GENERATOR), Some(ec::GENERATOR));
        assert_eq!(
            ec::multiply(ec::N, ec::GENERATOR),
            None,
            "n * G must be the point at infinity"
        );
        let (a, pa) = keypair();
        let (b, pb) = keypair();
        assert_eq!(ec::shared_x(a, &pb), ec::shared_x(b, &pa));
        assert_eq!(pb.len(), 66);
        assert!(pb.starts_with("04"));
        assert_eq!(ec::shared_x(a, &pb).unwrap().len(), 32);
    }

    #[test]
    fn device_code_is_sixteen_char_prefix_and_md5() {
        let code = device_code("Mac17,8", "abcdefghijkl");
        assert_eq!(code.len(), 64);
        assert!(code.starts_with("MAC0000000000Mac17,8abcdefghijkl"));
        let prefix = &code[..32];
        assert_eq!(
            &code[32..],
            md5_upper(format!("{prefix}{SIGN_KEY}").as_bytes())
        );
    }

    #[test]
    fn aes_ecb_pkcs7_roundtrip_and_nist_block() {
        let key = b"D4Y5U3Y2M0C0T7N4P1P7O2N6E1I2Y1U6";
        for len in [0usize, 1, 15, 16, 17, 300] {
            let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let enc = aes_encrypt(key, &data);
            assert_eq!(enc.len() % 16, 0);
            assert_eq!(aes_decrypt(key, &enc).unwrap(), data);
            if len == 16 {
                // PKCS#7 adds a whole block when the input is aligned.
                assert_eq!(enc.len(), 32);
            }
        }
        // FIPS-197 AES-256 appendix C.3 (plaintext 00112233.., key 000102..).
        let key: Vec<u8> = (0..32u8).collect();
        let plain: Vec<u8> = (0..16u8).map(|i| i * 0x11).collect();
        let enc = aes_encrypt(&key, &plain);
        assert_eq!(&enc[..16], &hex_bytes("8EA2B7CA516745BFEAFC49904B496089"));
        assert!(matches!(
            aes_decrypt(&key, b"short"),
            Err(Failure::Protocol)
        ));
    }

    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn snappy_and_protobuf_roundtrip() {
        let data = vec![42u8; 1000];
        assert_eq!(decompress(&compress(&data).unwrap()).unwrap(), data);
        let fields = pb::parse(&pb::str_field(2, "hello")).unwrap();
        assert_eq!(pb::string(&fields, 2).as_deref(), Some("hello"));
        assert_eq!(
            pb::varint_of(&pb::parse(&pb::varint_field(3, 0)).unwrap(), 3),
            Some(0)
        );
        assert!(pb::parse(&[0x08]).is_none());
    }

    #[test]
    fn sign_matches_reference_vector() {
        assert_eq!(
            sign(&["5", "3.0.0(670)", "2", "1", "AD", "t", "42"]),
            "35E23A6655A8857703953C3E1C378E1314E6D6D75DBE8B857D579392F3523749"
        );
    }

    #[test]
    fn result_prefers_v2_text_and_keeps_v1_fallback() {
        let mut inner = pb::varint_field(5, 1);
        inner.extend(pb::str_field(4, "旧文本"));
        inner.extend(pb::str_field(14, "新文本"));
        let (end, text) = parse_result(&pb::bytes_field(1, &inner)).unwrap();
        assert!(end);
        assert_eq!(text.as_deref(), Some("新文本"));
        let mut only_v1 = pb::varint_field(5, 0);
        only_v1.extend(pb::str_field(4, "旧文本"));
        let (end, text) = parse_result(&pb::bytes_field(1, &only_v1)).unwrap();
        assert!(!end);
        assert_eq!(text.as_deref(), Some("旧文本"));
        assert_eq!(parse_result(b"").unwrap(), (false, None));
        assert_eq!(parse_result(&[0x0f]).unwrap_err(), Failure::Protocol);
    }

    #[test]
    fn voice_payload_fields_and_framing() {
        let payload = voice_payload("123", Some(&[1, 2, 3]), 2, 96, true);
        let outer = pb::parse(&payload).unwrap();
        let inner = pb::parse(pb::bytes(&outer, 1).unwrap()).unwrap();
        assert_eq!(pb::string(&inner, 2).as_deref(), Some("123"));
        assert_eq!(pb::bytes(&inner, 4), Some(&[1, 2, 3][..]));
        assert_eq!(pb::varint_of(&inner, 5), Some(5));
        assert_eq!(pb::varint_of(&inner, 6), Some(1));
        assert_eq!(pb::varint_of(&inner, 7), Some(2));
        assert_eq!(pb::varint_of(&inner, 11), Some(96));
        assert_eq!(pb::varint_of(&inner, 24), Some(1));

        let poll = voice_payload("123", None, 0, 96, true);
        let inner = pb::parse(pb::bytes(&pb::parse(&poll).unwrap(), 1).unwrap()).unwrap();
        assert!(pb::bytes(&inner, 4).is_none());
        assert!(pb::varint_of(&inner, 7).is_none());

        let mut total = 0;
        let first = build_chunk(&mut total, true, &[vec![9, 9], vec![8]]);
        assert_eq!(&first[..13], b"#!OPUS_RAW_V1");
        assert_eq!(&first[13..16], &[2, 1, 0]);
        assert_eq!(&first[16..20], &[2, 0, 9, 9]);
        assert_eq!(&first[20..23], &[1, 0, 8]);
        assert_eq!(total, first.len() as u64);
        let mut total = 5;
        assert!(build_chunk(&mut total, false, &[]).is_empty());
        assert_eq!(total, 5);
    }

    #[test]
    fn reply_envelope_parsing() {
        let mut header = pb::str_field(1, "Kb-CompressionType");
        header.extend(pb::str_field(2, "2"));
        let mut rsp = pb::varint_field(2, 200);
        rsp.extend(pb::bytes_field(4, &header));
        rsp.extend(pb::bytes_field(5, b"cipher"));
        let mut outer = pb::varint_field(2, 7);
        outer.extend(pb::bytes_field(4, &rsp));
        let (seq, reply) = parse_reply(&outer).unwrap();
        assert_eq!(seq, 7);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"cipher");
        assert_eq!(reply.header("kb-compressiontype"), Some("2"));
        assert!(matches!(check(&reply), Ok(())));
        assert_eq!(
            check(&Reply {
                status: 5004,
                headers: vec![],
                body: vec![]
            })
            .unwrap_err(),
            Failure::Session
        );
        assert!(Failure::Session.retry());
        assert!(!Failure::Protocol.retry());
    }

    #[test]
    fn reject_oversized_decompressed_reply() {
        let compressed = compress(&vec![0; MAX_RESULT + 1]).unwrap();
        assert!(compressed.len() < MAX_RESULT);
        assert_eq!(decompress(&compressed), Err(Failure::Protocol));
    }

    #[test]
    fn replay_of_a_closed_minute_uses_the_same_chunks_as_live_audio() {
        let mut audio = Audio::default();
        let mut live = Vec::new();
        for i in 0..600 {
            let offset = audio.data.len();
            audio.data.extend_from_slice(&[i as u8; CHUNK_PCM]);
            let (range, last) = next_chunk(&audio, offset).unwrap();
            assert!(!last);
            assert_eq!(range, offset..offset + CHUNK_PCM);
            live.push(range);
        }
        let end = audio.data.len();
        assert!(next_chunk(&audio, end).is_none());
        audio.done = true;
        assert_eq!(next_chunk(&audio, end), Some((end..end, true)));

        let mut offset = 0;
        for expected in live {
            let (range, last) = next_chunk(&audio, offset).unwrap();
            assert!(!last);
            assert_eq!(range, expected);
            offset = range.end;
        }
        assert_eq!(next_chunk(&audio, offset), Some((end..end, true)));
    }

    #[test]
    fn only_the_final_chunk_may_contain_a_short_frame() {
        for tail in [2, PACKET, PACKET + 2, CHUNK_PCM - 2] {
            let mut audio = Audio {
                data: vec![0; CHUNK_PCM + tail],
                done: false,
            };
            assert!(next_chunk(&audio, CHUNK_PCM).is_none());
            audio.done = true;
            assert_eq!(next_chunk(&audio, 0), Some((0..CHUNK_PCM, false)));
            assert_eq!(
                next_chunk(&audio, CHUNK_PCM),
                Some((CHUNK_PCM..CHUNK_PCM + tail, true))
            );
        }
    }

    #[test]
    fn frames_encode_silence() {
        let mut encoder = OpusEncoder::new().unwrap();
        let frame = encode_frame(&mut encoder, &[0; PACKET]).unwrap();
        assert!(!frame.is_empty() && frame.len() < 4000);
        // A short tail is padded, not dropped.
        let short = encode_frame(&mut encoder, &[0; 10]).unwrap();
        assert!(!short.is_empty());
    }

    /// Network check against the live WeType gateway:
    /// `TINGKEY_WETYPE_PCM=speech.wav cargo test --lib wetype -- --ignored --nocapture`
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "network: set TINGKEY_WETYPE_PCM to a 16 kHz mono s16le WAV or PCM file"]
    async fn live_transcribe() {
        let path = std::env::var("TINGKEY_WETYPE_PCM").expect("TINGKEY_WETYPE_PCM");
        let raw = std::fs::read(path).unwrap();
        let pcm = if raw.starts_with(b"RIFF") {
            let offset = raw
                .windows(4)
                .position(|w| w == b"data")
                .expect("WAV data chunk")
                + 8;
            raw[offset..].to_vec()
        } else {
            raw
        };
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let feeder = tokio::spawn(async move {
            for chunk in pcm.chunks(3200) {
                if tx.send(chunk.to_vec()).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        });
        let partials = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let sink = partials.clone();
        let text = transcribe(
            rx,
            Some(move |t: &str| sink.borrow_mut().push(t.to_owned())),
        )
        .await
        .expect("live transcription");
        let _ = feeder.await;
        println!("partials={:?} final={text:?}", partials.borrow());
        assert!(!text.trim().is_empty());
    }
}
