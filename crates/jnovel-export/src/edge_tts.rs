// Adapted from Tomato-Novel-Downloader edge_tts.rs (MIT).
// Pure-Rust Edge Read Aloud WebSocket synthesizer using tungstenite + rustls.

use std::net::TcpStream;
use std::time::{SystemTime, UNIX_EPOCH};

use jnovel_core::SourceError;
use serde::{Deserialize, Serialize};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::header;
use tungstenite::stream::MaybeTlsStream;

use crate::edge_tts_drm::generate_sec_ms_gec;

const USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 10; HD1913) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.7499.193 Mobile Safari/537.36 EdgA/143.0.3650.125";
const ORIGIN: &str = "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold";
const WSS_URL_PREFIX: &str = "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken=6A5AA1D4EAFF4E9FB37E23D68491D6F4&ConnectionId=";
const SEC_MS_GEC_VERSION: &str = "2-155.0.4283.45";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechConfig {
    #[serde(default = "default_voice")]
    pub voice_name: String,
    #[serde(default = "default_audio_format")]
    pub audio_format: String,
    #[serde(default)]
    pub pitch: i32,
    #[serde(default)]
    pub rate: i32,
    #[serde(default)]
    pub volume: i32,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        Self {
            voice_name: default_voice(),
            audio_format: default_audio_format(),
            pitch: 0,
            rate: 0,
            volume: 0,
        }
    }
}

fn default_voice() -> String {
    "zh-CN-XiaoxiaoNeural".to_string()
}

fn default_audio_format() -> String {
    "audio-24khz-48kbitrate-mono-mp3".to_string()
}

pub struct EdgeTtsClient {
    websocket: tungstenite::WebSocket<MaybeTlsStream<TcpStream>>,
}

impl EdgeTtsClient {
    pub fn connect() -> Result<Self, SourceError> {
        let request = build_websocket_request()?;
        let (websocket, _) = tungstenite::connect(request)
            .map_err(|e| SourceError::Network(format!("connect edge tts websocket: {e}")))?;
        Ok(Self { websocket })
    }

    pub fn synthesize(
        &mut self,
        text: &str,
        config: &SpeechConfig,
    ) -> Result<Vec<u8>, SourceError> {
        self.websocket
            .send(build_config_message(config))
            .map_err(|e| SourceError::Network(format!("send speech.config: {e}")))?;
        self.websocket
            .send(build_ssml_message(text, config))
            .map_err(|e| SourceError::Network(format!("send ssml: {e}")))?;

        let mut audio_bytes = Vec::new();
        let mut turn_start = false;
        let mut response = false;
        let mut turn_end = false;

        while !turn_end {
            let message = self
                .websocket
                .read()
                .map_err(|e| SourceError::Network(format!("read edge tts websocket: {e}")))?;
            if let Some(payload) =
                process_message(message, &mut turn_start, &mut response, &mut turn_end)?
            {
                audio_bytes.extend_from_slice(&payload);
            }
        }
        Ok(audio_bytes)
    }
}

fn build_websocket_request() -> Result<tungstenite::handshake::client::Request, SourceError> {
    let conn_id = uuid::Uuid::new_v4().simple().to_string();
    let sec_ms_gec = generate_sec_ms_gec();

    let mut request = format!(
        "{WSS_URL_PREFIX}{conn_id}&Sec-MS-GEC={sec_ms_gec}&Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}"
    )
    .into_client_request()
    .map_err(|e| SourceError::Network(format!("build websocket request: {e}")))?;

    let headers = request.headers_mut();
    headers.insert(header::PRAGMA, "no-cache".parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    headers.insert(header::USER_AGENT, USER_AGENT.parse().unwrap());
    headers.insert(header::ORIGIN, ORIGIN.parse().unwrap());
    Ok(request)
}

fn unix_timestamp_header() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{secs}")
}

fn build_config_message(config: &SpeechConfig) -> Message {
    let ts = unix_timestamp_header();
    let msg = format!(
        "X-Timestamp:{ts}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"true\"}},\"outputFormat\":\"{}\"}}}}}}}}",
        config.audio_format
    );
    Message::Text(msg.into())
}

fn build_ssml_message(text: &str, config: &SpeechConfig) -> Message {
    let ssml = format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='zh-CN'><voice name='{}'><prosody pitch='{:+}Hz' rate='{:+}%' volume='{:+}%'>{}</prosody></voice></speak>",
        xml_escape(&config.voice_name),
        config.pitch,
        config.rate,
        config.volume,
        xml_escape(text),
    );
    let request_id = uuid::Uuid::new_v4().simple().to_string();
    let ts = unix_timestamp_header();
    let msg = format!(
        "X-RequestId:{request_id}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{ts}\r\nPath:ssml\r\n\r\n{ssml}"
    );
    Message::Text(msg.into())
}

fn process_message(
    message: Message,
    turn_start: &mut bool,
    response: &mut bool,
    turn_end: &mut bool,
) -> Result<Option<Vec<u8>>, SourceError> {
    match message {
        Message::Text(text) => {
            if text.contains("audio.metadata") {
                Ok(None)
            } else if text.contains("turn.start") {
                *turn_start = true;
                Ok(None)
            } else if text.contains("response") {
                *response = true;
                Ok(None)
            } else if text.contains("turn.end") {
                *turn_end = true;
                Ok(None)
            } else {
                Err(SourceError::Network(format!(
                    "unexpected edge tts text message: {text}"
                )))
            }
        }
        Message::Binary(bytes) => {
            if (*turn_start || *response) && bytes.len() >= 2 {
                let header_len = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
                let start = header_len + 2;
                if start <= bytes.len() {
                    return Ok(Some(bytes[start..].to_vec()));
                }
            }
            Ok(None)
        }
        Message::Close(_) => {
            *turn_end = true;
            Ok(None)
        }
        _ => Ok(None),
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_uses_v2_token_and_required_headers() {
        let request = build_websocket_request().unwrap();
        let query = request.uri().query().unwrap();
        let fields: std::collections::HashMap<_, _> = query
            .split('&')
            .filter_map(|part| part.split_once('='))
            .collect();
        assert_eq!(fields["Sec-MS-GEC-Version"], SEC_MS_GEC_VERSION);
        assert!(
            regex::Regex::new(r"^[0-9A-F]{16}-[0-9A-F]{64}$")
                .unwrap()
                .is_match(fields["Sec-MS-GEC"])
        );
        assert!(request.headers().contains_key("origin"));
        assert!(request.headers().contains_key("user-agent"));
    }
}
