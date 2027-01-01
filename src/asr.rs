//! Volcengine streaming ASR. No code in this module touches files or the UI.
//! A new connection, bounded in-memory replay buffer and result channel belong
//! to one gesture. Dropping the session future closes its socket immediately.
use crate::recording::{Audio, CaptureError, recognize};
use flate2::read::GzDecoder;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::mpsc::Receiver,
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async_tls_with_config,
    tungstenite::{
        Error as WsError, Message, client::IntoClientRequest, handshake::client::Request,
        http::HeaderValue, protocol::WebSocketConfig,
    },
};
use uuid::Uuid;

const ENDPOINT: &str = "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async";
const MAX_RESULT: usize = 8 * 1024 * 1024;
// 16 kHz, mono, signed 16-bit PCM. A live packet fits one AudioQueue buffer.
const LIVE_PACKET: usize = 3200; // 100 ms
const PACKET: usize = 6400; // 200 ms for final-only output
const ACCELERATE_SCORE: u8 = 12; // Volcengine supports 0..=20.
const FINAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Never derive Debug: a formatted error or configuration must not disclose keys.
#[derive(Clone)]
pub struct Keys {
    pub app_id: String,
    pub secret: String,
}
impl Keys {
    pub fn valid(&self) -> bool {
        self.app_id.len() <= 256
            && (self.app_id.is_empty() || header_value(&self.app_id))
            && self.secret.len() <= 2048
            && header_value(&self.secret)
    }
}
fn header_value(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|c| c.is_ascii_graphic())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Network,
    Auth,
    Service,
    Parameters,
    Protocol,
    NoSpeech,
    Overrun,
    Timeout,
}
impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Network => "识别连接中断，请检查网络",
            Self::Auth => "鉴权失败，请核对密钥与已开通的资源",
            Self::Service => "识别服务暂不可用",
            Self::Parameters => "语音请求被拒绝，请核对资源和录音",
            Self::Protocol => "无法解析语音服务响应",
            Self::NoSpeech => "没有识别到语音",
            Self::Overrun => "录音已达到缓冲上限",
            Self::Timeout => "等待语音服务超时",
        }
    }
    pub(crate) fn retry(self) -> bool {
        matches!(self, Self::Network | Self::Service | Self::Timeout)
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

fn request(keys: &Keys, resource: &str) -> Result<Request> {
    if !keys.valid() || !header_value(resource) {
        return Err(Failure::Parameters);
    }
    let mut req = ENDPOINT
        .into_client_request()
        .map_err(|_| Failure::Parameters)?;
    let h = req.headers_mut();
    let mut set = |name: &'static str, value: &str| -> Result<()> {
        let mut val = HeaderValue::from_str(value).map_err(|_| Failure::Parameters)?;
        val.set_sensitive(true);
        h.insert(name, val);
        Ok(())
    };
    if keys.app_id.is_empty() {
        set("x-api-key", &keys.secret)?;
    } else {
        set("x-api-app-key", &keys.app_id)?;
        set("x-api-access-key", &keys.secret)?;
    }
    set("x-api-resource-id", resource)?;
    set("x-api-request-id", &Uuid::new_v4().to_string())?;
    set("x-api-connect-id", &Uuid::new_v4().to_string())?;
    set("x-api-sequence", "-1")?;
    Ok(req)
}

fn frame(kind: u8, encoding: u8, data: &[u8]) -> Message {
    let mut buf = Vec::with_capacity(data.len() + 8);
    buf.extend([0x11, kind, encoding, 0]);
    buf.extend((data.len() as u32).to_be_bytes());
    buf.extend(data);
    Message::Binary(buf.into())
}

fn init(hotwords: &[String], live: bool) -> Message {
    let mut params = json!({
        "user":{"uid":"tingkey"},
        "audio":{"format":"pcm","codec":"raw","rate":16000,"bits":16,"channel":1},
        "request":{"model_name":"bigmodel","enable_itn":true,"enable_punc":true,
            "enable_ddc":false,"enable_nonstream":true,"result_type":"full","show_utterances":true}
    });
    if live {
        // Let the first pass show tentative characters early. The second
        // pass still corrects the full sentence, including punctuation.
        params["request"]["enable_accelerate_text"] = json!(true);
        params["request"]["accelerate_score"] = json!(ACCELERATE_SCORE);
    }
    if !hotwords.is_empty() {
        let words: Vec<_> = hotwords.iter().map(|w| json!({"word":w})).collect();
        params["request"]["corpus"] = json!({"context":json!({"hotwords":words}).to_string()});
    }
    frame(0x10, 0x10, params.to_string().as_bytes())
}

fn number(b: &[u8], offset: usize) -> Result<u32> {
    let bytes = b.get(offset..offset + 4).ok_or(Failure::Protocol)?;
    Ok(u32::from_be_bytes(
        bytes.try_into().map_err(|_| Failure::Protocol)?,
    ))
}

fn parse(b: &[u8]) -> Result<(bool, Option<String>)> {
    if b.len() < 8 || b.len() > MAX_RESULT || b[0] >> 4 != 1 {
        return Err(Failure::Protocol);
    }
    let header = usize::from(b[0] & 15) * 4;
    if header < 4 || header + 4 > b.len() {
        return Err(Failure::Protocol);
    }
    let kind = b[1] >> 4;
    if kind == 15 {
        return Err(match number(b, header)? {
            45000081 => Failure::Timeout,
            45000001..=45999999 => Failure::Parameters,
            55000000..=55999999 => Failure::Service,
            _ => Failure::Protocol,
        });
    }
    if kind != 9 || b[2] >> 4 != 1 {
        return Err(Failure::Protocol);
    }
    let flags = b[1] & 15;
    let mut offset = header + if flags & 1 != 0 { 4 } else { 0 };
    // Some servers include a sequence even when only the final bit is set.
    if flags & 1 == 0 && offset + 4 + number(b, offset)? as usize != b.len() {
        offset += 4;
    }
    let size = number(b, offset)? as usize;
    if offset + 4 + size != b.len() {
        return Err(Failure::Protocol);
    }
    let payload = &b[offset + 4..];
    let mut decoded = Vec::new();
    let json = match b[2] & 15 {
        0 => payload,
        1 => {
            GzDecoder::new(payload)
                .take(MAX_RESULT as u64 + 1)
                .read_to_end(&mut decoded)
                .map_err(|_| Failure::Protocol)?;
            if decoded.len() > MAX_RESULT {
                return Err(Failure::Protocol);
            }
            &decoded
        }
        _ => return Err(Failure::Protocol),
    };
    let result: Value = serde_json::from_slice(json).map_err(|_| Failure::Protocol)?;
    let text = result
        .pointer("/result/text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    Ok((flags & 2 != 0, text))
}

fn map_error(error: WsError) -> Failure {
    use tokio_tungstenite::tungstenite::error::ProtocolError;
    match error {
        WsError::Http(response) => match response.status().as_u16() {
            401 | 403 => Failure::Auth,
            408 | 429 | 500..=599 => Failure::Service,
            _ => Failure::Parameters,
        },
        WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake)
        | WsError::Io(_)
        | WsError::ConnectionClosed
        | WsError::AlreadyClosed
        | WsError::Tls(_) => Failure::Network,
        _ => Failure::Protocol,
    }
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
                "ASR first partial"
            );
        }
        self.catch_up = 0;
        self.shown = len;
        publish(text);
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    socket: WebSocketStream<S>,
    audio: &mut Audio,
    rx: &mut Receiver<Vec<u8>>,
    hotwords: &[String],
    updates: &mut Updates<impl FnMut(&str)>,
) -> Result<String> {
    let live = updates.publish.is_some();
    let packet = if live { LIVE_PACKET } else { PACKET };
    updates.catch_up = updates.shown;
    let (mut sink, mut stream) = socket.split();
    audio
        .during(
            rx,
            timeout(Duration::from_secs(15), sink.send(init(hotwords, live))),
        )
        .await?
        .map_err(|_| Failure::Timeout)?
        .map_err(map_error)?;
    let mut sent = 0;
    let mut last = false;
    let mut text = None;
    let mut deadline = tokio::time::Instant::now();
    loop {
        let send_ready = !last && (audio.done || audio.data.len() - sent >= packet);
        tokio::select! {
            _ = tokio::time::sleep_until(deadline), if last => return Err(Failure::Timeout),
            incoming = stream.next() => {
                match incoming.ok_or(Failure::Network)?.map_err(map_error)? {
                    Message::Binary(b) => {
                        let (final_packet, new_text) = parse(&b)?;
                        if let Some(next) = new_text && text.as_ref() != Some(&next) {
                            // result_type=full: each hypothesis supersedes the
                            // previous one, and may correct earlier words.
                            // Even after the audio tail, the first usable
                            // hypothesis can arrive before the final pass.
                            if !final_packet {
                                updates.partial(&next);
                            }
                            text = Some(next);
                        }
                        if final_packet {
                            // A server that stopped early hasn't acknowledged
                            // the entire utterance. Replay from the start.
                            if !last { return Err(Failure::Network); }
                            return text.ok_or(Failure::NoSpeech);
                        }
                    }
                    Message::Ping(_) => audio.during(rx, timeout(Duration::from_secs(15), sink.flush()))
                        .await?.map_err(|_| Failure::Timeout)?.map_err(map_error)?,
                    Message::Close(_) => return Err(Failure::Network),
                    _ => {}
                }
            }
            _ = std::future::ready(()), if send_ready => {
                let end = audio.data.len().min(sent + packet);
                last = audio.done && end == audio.data.len();
                let msg = frame(if last { 0x22 } else { 0x20 }, 0, &audio.data[sent..end]);
                audio.during(rx, timeout(Duration::from_secs(15), sink.send(msg)))
                    .await?.map_err(|_| Failure::Timeout)?.map_err(map_error)?;
                if sent == 0 {
                    tracing::debug!(first_send_ms = updates.started.elapsed().as_millis() as u64,
                        "ASR first audio packet");
                }
                sent = end;
                if last { deadline = tokio::time::Instant::now() + FINAL_TIMEOUT; }
            }
            result = audio.next(rx), if !audio.done => result?,
        }
    }
}

async fn connect(
    keys: &Keys,
    resource: &str,
    audio: &mut Audio,
    rx: &mut Receiver<Vec<u8>>,
) -> Result<WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>> {
    let socket = audio
        .prepare(rx, async {
            TcpStream::connect(("openspeech.bytedance.com", 443))
                .await
                .map_err(|_| Failure::Network)
        })
        .await?;
    socket.set_nodelay(true).map_err(|_| Failure::Network)?;
    let req = request(keys, resource)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_RESULT))
        .max_frame_size(Some(MAX_RESULT));
    // A single TLS handshake to the fixed service. Never forward authentication on redirects.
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
    keys: &Keys,
    resource: &str,
    words: &[String],
    rx: Receiver<Vec<u8>>,
    partial: Option<impl FnMut(&str)>,
) -> Result<String> {
    let mut updates = Updates::new(partial);
    recognize(rx, Failure::retry, async |audio, rx| {
        let socket = timeout(Duration::from_secs(10), connect(keys, resource, audio, rx))
            .await
            .map_err(|_| Failure::Timeout)??;
        exchange(socket, audio, rx, words, &mut updates).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn reply(flags: u8, seq: Option<i32>, text: &str, gzip: bool) -> Vec<u8> {
        let mut msg = vec![0x11, 0x90 | flags, 0x10 | u8::from(gzip), 0];
        if let Some(seq) = seq {
            msg.extend(seq.to_be_bytes());
        }
        let mut body = json!({"result":{"text":text}}).to_string().into_bytes();
        if gzip {
            let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
            gz.write_all(&body).unwrap();
            body = gz.finish().unwrap();
        }
        msg.extend((body.len() as u32).to_be_bytes());
        msg.extend(body);
        msg
    }

    #[test]
    fn headers_match_both_generations_and_are_redacted() {
        let mut k = Keys {
            app_id: "sample-app".into(),
            secret: "sample-key".into(),
        };
        let h = request(&k, "resource").unwrap().into_parts().0.headers;
        assert_eq!(h["x-api-app-key"], "sample-app");
        assert_eq!(h["x-api-access-key"], "sample-key");
        assert!(!h.contains_key("x-api-key"));
        assert!(!format!("{h:?}").contains("sample-key"));
        k.app_id.clear();
        let h = request(&k, "resource").unwrap().into_parts().0.headers;
        assert_eq!(h["x-api-key"], "sample-key");
        assert!(!h.contains_key("x-api-access-key"));
        assert!(!h.contains_key("x-api-app-key"));
        assert!(h["x-api-key"].is_sensitive());
        k.secret.push('\n');
        assert!(request(&k, "resource").is_err());
        assert!(!Failure::Auth.retry());
    }

    #[test]
    fn reply_variants_with_and_without_sequence() {
        for (flag, seq) in [
            (0, None),
            (1, Some(5)),
            (2, None),
            (2, Some(-2)),
            (3, Some(-11)),
        ] {
            for gzip in [false, true] {
                assert_eq!(
                    parse(&reply(flag, seq, "听键", gzip)),
                    Ok((flag >= 2, Some("听键".into())))
                );
            }
        }
        assert_eq!(parse(&reply(2, None, " ", false)), Ok((true, None)));
    }
    #[test]
    fn incomplete_and_error_frames_do_not_leak_payloads() {
        let body = reply(3, Some(-4), "test", true);
        for i in 0..body.len() {
            assert_eq!(parse(&body[..i]), Err(Failure::Protocol));
        }
        let mut err = vec![0x11, 0xf0, 0x10, 0];
        err.extend(55_000_001u32.to_be_bytes());
        err.extend([0, 0, 0, 0]);
        assert_eq!(parse(&err), Err(Failure::Service));
        assert!(Failure::Service.retry());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn blocked_socket_write_keeps_accepting_microphone_data() {
        // The initial request cannot fit until the server starts reading.
        // With a stalled microphone consumer this would deadlock on send #2.
        let (a, b) = tokio::io::duplex(64);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let (tx, mut rx) = mpsc::channel(1);
        let mut audio = Audio::default();
        let mut updates = Updates::new(None::<fn(&str)>);
        let server = async move {
            for n in 1..=5 {
                tx.send(vec![n; LIVE_PACKET]).await.unwrap();
            }
            drop(tx);
            remote.next().await.unwrap().unwrap();
            let mut received = Vec::new();
            loop {
                let frame = remote.next().await.unwrap().unwrap().into_data();
                assert!(frame.len() <= PACKET + 8);
                received.extend_from_slice(&frame[8..]);
                if frame[1] == 0x22 {
                    break;
                }
            }
            assert_eq!(received.len(), 5 * LIVE_PACKET);
            for (i, bytes) in received.as_chunks::<LIVE_PACKET>().0.iter().enumerate() {
                assert!(bytes.iter().all(|&b| b == i as u8 + 1));
            }
            remote
                .send(Message::Binary(reply(2, None, "完成", false).into()))
                .await
                .unwrap();
        };
        let run = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut updates),
                server
            )
        };
        let (out, ()) = timeout(Duration::from_secs(3), run).await.unwrap();
        assert_eq!(out.as_deref(), Ok("完成"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn websocket_stream_has_one_tail_and_waits_for_final() {
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let (tx, mut rx) = mpsc::channel(4);
        let mut audio = Audio::default();
        let mut updates = Updates::new(None::<fn(&str)>);
        let words = ["听键".to_string()];
        let server = async move {
            let start = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(&start[..4], &[0x11, 0x10, 0x10, 0]);
            let params: Value = serde_json::from_slice(&start[8..]).unwrap();
            assert_eq!(params["audio"]["rate"], 16000);
            assert_eq!(params["audio"]["bits"], 16);
            assert_eq!(params["audio"]["channel"], 1);
            assert_eq!(params["request"]["result_type"], "full");
            assert_eq!(params["request"]["enable_nonstream"], true);
            assert!(params["request"].get("enable_accelerate_text").is_none());
            assert!(params["request"].get("accelerate_score").is_none());
            assert!(
                params["request"]["corpus"]["context"]
                    .as_str()
                    .unwrap()
                    .contains("听键")
            );
            tx.send(vec![0; PACKET / 2]).await.unwrap();
            tx.send(vec![0; PACKET / 2]).await.unwrap();
            let first = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(first[1], 0x20);
            assert_eq!(number(&first, 4).unwrap() as usize, PACKET);
            remote
                .send(Message::Binary(reply(1, Some(1), "partial", false).into()))
                .await
                .unwrap();
            tx.send(vec![0; 240]).await.unwrap();
            drop(tx);
            let last = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(last[1], 0x22);
            assert_eq!(last.len(), 248);
            remote
                .send(Message::Binary(reply(3, Some(-1), "完成", true).into()))
                .await
                .unwrap();
        };
        let run = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &words, &mut updates),
                server
            )
        };
        let (result, ()) = timeout(Duration::from_secs(3), run).await.unwrap();
        assert_eq!(result.as_deref(), Ok("完成"));
        assert_eq!(audio.data.len(), PACKET + 240);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_revisions_arrive_before_microphone_close_and_final_is_delivered_once() {
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let (tx, mut rx) = mpsc::channel(4);
        let (notify, mut updates) = mpsc::unbounded_channel();
        let mut publisher = Updates::new(Some(move |s: &str| notify.send(s.to_owned()).unwrap()));
        let mut audio = Audio::default();
        let server = async move {
            let init = remote.next().await.unwrap().unwrap().into_data();
            let params: Value = serde_json::from_slice(&init[8..]).unwrap();
            assert_eq!(params["request"]["enable_accelerate_text"], true);
            assert_eq!(params["request"]["accelerate_score"], ACCELERATE_SCORE);
            assert_eq!(params["request"]["enable_nonstream"], true);
            assert_eq!(params["request"]["result_type"], "full");
            // Supply exactly 100 ms, without closing the stream or sending
            // a second buffer until the first words reach the publisher.
            tx.send(vec![0; 3200]).await.unwrap();
            let packet = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(packet[1], 0x20);
            assert_eq!(number(&packet, 4), Ok(3200));
            for (seq, text) in [(1, "我想卖"), (2, "我想卖"), (3, "我想买书")] {
                remote
                    .send(Message::Binary(reply(1, Some(seq), text, true).into()))
                    .await
                    .unwrap();
                if seq != 2 {
                    // Keep the audio sender open until the UI sees both changes.
                    assert_eq!(updates.recv().await.as_deref(), Some(text));
                }
            }
            drop(tx);
            assert_eq!(remote.next().await.unwrap().unwrap().into_data()[1], 0x22);
            remote
                .send(Message::Binary(
                    reply(3, Some(-4), "我想买书。", false).into(),
                ))
                .await
                .unwrap();
            updates
        };
        let run = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut publisher),
                server
            )
        };
        let (out, mut updates) = timeout(Duration::from_secs(3), run).await.unwrap();
        assert_eq!(out.as_deref(), Ok("我想买书。"));
        assert!(updates.try_recv().is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn replay_after_premature_final_includes_all_audio() {
        let (tx, mut rx) = mpsc::channel(4);
        tx.send(vec![0; LIVE_PACKET]).await.unwrap();
        let mut audio = Audio::default();
        let mut updates = Updates::new(Some(|_: &str| {
            panic!("premature final must not be published")
        }));
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let abort = async move {
            remote.next().await.unwrap().unwrap();
            let frame = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(frame.len(), LIVE_PACKET + 8);
            remote
                .send(Message::Binary(reply(3, Some(-1), "discard", false).into()))
                .await
                .unwrap();
        };
        let first = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut updates),
                abort
            )
        };
        let (err, ()) = timeout(Duration::from_secs(2), first).await.unwrap();
        assert_eq!(err, Err(Failure::Network));
        assert_eq!(audio.data.len(), LIVE_PACKET);
        tx.send(vec![0; 48]).await.unwrap();
        drop(tx);
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let replay = async move {
            remote.next().await.unwrap().unwrap();
            let frame = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(frame.len(), LIVE_PACKET + 8);
            assert_eq!(frame[1], 0x20);
            let frame = remote.next().await.unwrap().unwrap().into_data();
            assert_eq!(frame.len(), 48 + 8);
            assert_eq!(frame[1], 0x22);
            remote
                .send(Message::Binary(reply(2, None, "complete", false).into()))
                .await
                .unwrap();
        };
        let second = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut updates),
                replay
            )
        };
        let (result, ()) = timeout(Duration::from_secs(2), second).await.unwrap();
        assert_eq!(result.as_deref(), Ok("complete"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dial_overlaps_input_but_does_not_proceed_without_audio() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut audio = Audio::default();
        let (begun, wait) = tokio::sync::oneshot::channel();
        let dial = async {
            begun.send(()).unwrap();
            Ok::<_, Failure>(42)
        };
        let run = async {
            tokio::join!(audio.prepare(&mut rx, dial), async {
                wait.await.unwrap();
                tx.send(vec![5; LIVE_PACKET]).await.unwrap();
            })
        };
        let (socket, ()) = timeout(Duration::from_secs(1), run).await.unwrap();
        assert_eq!(socket, Ok(42));
        assert_eq!(audio.data, vec![5; LIVE_PACKET]);

        let mut audio = Audio::default();
        let dial = async {
            drop(tx);
            Ok(42)
        };
        assert_eq!(audio.prepare(&mut rx, dial).await, Err(Failure::NoSpeech));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn replay_catches_up_and_resumes_before_release() {
        let (tx, mut rx) = mpsc::channel(2);
        let mut audio = Audio::default();
        let (send, mut shown) = mpsc::unbounded_channel();
        let mut updates = Updates::new(Some(|s: &str| send.send(s.to_string()).unwrap()));
        // First connection had already delivered this draft to the editor.
        updates.partial("今天去");
        assert_eq!(shown.recv().await.as_deref(), Some("今天去"));
        audio.data = vec![1; LIVE_PACKET];
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let server = async move {
            remote.next().await.unwrap().unwrap();
            remote.next().await.unwrap().unwrap();
            for text in ["今", "今天去公园", "去公园"] {
                remote
                    .send(Message::Binary(reply(0, None, text, false).into()))
                    .await
                    .unwrap();
            }
            // Suppress the replayed prefix only. A real revision after
            // catching up can still shorten the draft.
            assert_eq!(shown.recv().await.as_deref(), Some("今天去公园"));
            assert_eq!(shown.recv().await.as_deref(), Some("去公园"));
            drop(tx);
            assert_eq!(remote.next().await.unwrap().unwrap().into_data()[1], 0x22);
            remote
                .send(Message::Binary(reply(2, None, "去公园。", false).into()))
                .await
                .unwrap();
        };
        let run = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut updates),
                server
            )
        };
        let (out, ()) = timeout(Duration::from_secs(2), run).await.unwrap();
        assert_eq!(out.as_deref(), Ok("去公园。"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn short_utterance_publishes_while_waiting_for_second_pass() {
        let (tx, mut rx) = mpsc::channel(1);
        tx.send(vec![0; 100]).await.unwrap();
        drop(tx);
        let (send, mut shown) = mpsc::unbounded_channel();
        let mut updates = Updates::new(Some(|s: &str| send.send(s.to_owned()).unwrap()));
        let mut audio = Audio::default();
        let (a, b) = tokio::io::duplex(65536);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut remote = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let server = async move {
            remote.next().await.unwrap().unwrap();
            assert_eq!(remote.next().await.unwrap().unwrap().into_data()[1], 0x22);
            remote
                .send(Message::Binary(reply(0, None, "好", false).into()))
                .await
                .unwrap();
            assert_eq!(shown.recv().await.as_deref(), Some("好"));
            remote
                .send(Message::Binary(reply(2, None, "好。", false).into()))
                .await
                .unwrap();
        };
        let run = async {
            tokio::join!(
                exchange(client, &mut audio, &mut rx, &[], &mut updates),
                server
            )
        };
        let (out, ()) = timeout(Duration::from_secs(2), run).await.unwrap();
        assert_eq!(out.as_deref(), Ok("好。"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn closed_recording_never_connects() {
        let (tx, rx) = mpsc::channel(1);
        drop(tx);
        let k = Keys {
            app_id: String::new(),
            secret: String::new(),
        };
        assert_eq!(
            transcribe(&k, "", &[], rx, None::<fn(&str)>).await,
            Err(Failure::NoSpeech)
        );
    }
}
