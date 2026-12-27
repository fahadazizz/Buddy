//! One live conversation with the AI: voice, text and pictures go in, its
//! voice, its words and its actions come out.

use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const CONNECT_WITHIN: Duration = Duration::from_secs(15);

/// An action the AI asked for.
#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Debug)]
pub enum Event {
    /// 24 kHz 16-bit mono PCM to play.
    Audio(Vec<u8>),
    Said(String),
    Heard(String),
    Calls(Vec<Call>),
    /// Calls it no longer wants (the person spoke).
    Cancelled(Vec<String>),
    Interrupted,
    TurnDone,
    /// Tokens the last answer was made from.
    Tokens(u64),
    Closed(String),
}

pub struct Live {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    key: String,
    waiting: std::collections::VecDeque<Event>,
    /// Takes this conversation up again on a new connection.
    pub resume: Option<String>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live")
    }
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// `text` without the key: errors can hold the address, and the key is in it.
fn redact(text: &str, key: &str) -> String {
    match key {
        "" => text.to_owned(),
        k => text.replace(k, "***"),
    }
}

/// A picture as a part of a turn.
pub fn picture(jpeg: &[u8]) -> Value {
    json!({"inlineData": {"mimeType": "image/jpeg", "data": b64(jpeg)}})
}

impl Live {
    pub async fn connect(
        model: &str,
        language: &str,
        key: &str,
        system: &str,
        tools: &[Value],
        resume: Option<String>,
    ) -> Result<Self, String> {
        let url = format!("{}?key={key}", ENDPOINT);
        let clean = |e: String| redact(&e, key);
        let (ws, _) = tokio::time::timeout(CONNECT_WITHIN, tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| "no connection within 15 s".to_owned())?
            .map_err(|e| clean(e.to_string()))?;
        let mut live = Self {
            ws,
            key: key.to_owned(),
            waiting: Default::default(),
            resume,
        };
        let resume = live.resume.clone();
        let mut setup = json!({
            "model": format!("models/{model}"),
            "generationConfig": {"responseModalities": ["AUDIO"],
                "speechConfig": {"languageCode": language}},
            "systemInstruction": {"parts": [{"text": system}]},
            // The talk key marks when the person speaks.
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}},
            // Pictures add up: past this the oldest part is dropped.
            "contextWindowCompression": {"triggerTokens": "24000", "slidingWindow": {"targetTokens": "12000"}},
            "sessionResumption": resume.as_ref().map_or(json!({}), |h| json!({"handle": h})),
            "inputAudioTranscription": {"languageCodes": [language]},
            "outputAudioTranscription": {"languageCodes": [language]},
        });
        if !tools.is_empty() {
            setup["tools"] = json!([{"functionDeclarations": tools}]);
        }
        live.send(json!({"setup": setup})).await?;
        loop {
            let m = tokio::time::timeout(CONNECT_WITHIN, live.message())
                .await
                .map_err(|_| "no answer to the setup within 15 s".to_owned())??;
            if m.get("setupComplete").is_some() {
                return Ok(live);
            }
        }
    }

    pub async fn send(&mut self, v: Value) -> Result<(), String> {
        self.ws
            .send(Message::text(v.to_string()))
            .await
            .map_err(|e| redact(&e.to_string(), &self.key))
    }

    /// Ends this connection: only then can another take the conversation up.
    pub async fn close(&mut self) {
        let end = async {
            let _ = self.ws.close(None).await;
            while let Some(Ok(_)) = self.ws.next().await {}
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), end).await;
    }

    pub async fn speech_begins(&mut self) -> Result<(), String> {
        self.send(json!({"realtimeInput": {"activityStart": {}}}))
            .await
    }

    pub async fn speech_ends(&mut self) -> Result<(), String> {
        self.send(json!({"realtimeInput": {"activityEnd": {}}}))
            .await
    }

    /// 16 kHz 16-bit mono.
    pub async fn hear(&mut self, pcm: &[i16]) -> Result<(), String> {
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.send(json!({"realtimeInput": {"audio":
            {"mimeType": "audio/pcm;rate=16000", "data": b64(&bytes)}}}))
            .await
    }

    /// Adds `parts` to the conversation; the AI answers only if `answer`.
    pub async fn turn(&mut self, parts: Vec<Value>, answer: bool) -> Result<(), String> {
        self.send(json!({"clientContent":
            {"turns": [{"role": "user", "parts": parts}], "turnComplete": answer}}))
            .await
    }

    pub async fn answer(&mut self, responses: Vec<Value>) -> Result<(), String> {
        self.send(json!({"toolResponse": {"functionResponses": responses}}))
            .await
    }

    async fn message(&mut self) -> Result<Value, String> {
        loop {
            return match self.ws.next().await {
                None => Err("the connection closed".into()),
                Some(Err(e)) => Err(redact(&e.to_string(), &self.key)),
                Some(Ok(Message::Close(c))) => Err(c.map_or("the connection closed".into(), |c| {
                    redact(&format!("closed ({}): {}", c.code, c.reason), &self.key)
                })),
                Some(Ok(Message::Text(t))) => serde_json::from_str(&t).map_err(|e| e.to_string()),
                Some(Ok(Message::Binary(b))) => {
                    serde_json::from_slice(&b).map_err(|e| e.to_string())
                }
                Some(Ok(_)) => continue,
            };
        }
    }

    /// The next thing that happened. Safe to drop while waiting.
    pub async fn next(&mut self) -> Event {
        loop {
            if let Some(e) = self.waiting.pop_front() {
                return e;
            }
            match self.message().await {
                Ok(m) => {
                    if let Some(h) = m.pointer("/sessionResumptionUpdate/newHandle") {
                        self.resume = h.as_str().filter(|h| !h.is_empty()).map(str::to_owned);
                    }
                    self.waiting.extend(events(&m));
                }
                Err(why) => return Event::Closed(why),
            }
        }
    }
}

fn events(m: &Value) -> Vec<Event> {
    let mut out = Vec::new();
    let text = |p: &str| m.pointer(p).and_then(Value::as_str).map(str::to_owned);
    let yes = |p: &str| m.pointer(p).and_then(Value::as_bool) == Some(true);
    if let Some(t) = text("/serverContent/inputTranscription/text") {
        out.push(Event::Heard(t));
    }
    if let Some(t) = text("/serverContent/outputTranscription/text") {
        out.push(Event::Said(t));
    }
    for p in m
        .pointer("/serverContent/modelTurn/parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(d) = p.pointer("/inlineData/data").and_then(Value::as_str)
            && let Ok(b) = base64::engine::general_purpose::STANDARD.decode(d)
        {
            out.push(Event::Audio(b));
        }
    }
    if let Some(calls) = m
        .pointer("/toolCall/functionCalls")
        .and_then(Value::as_array)
    {
        let s = |c: &Value, k: &str| c[k].as_str().unwrap_or_default().to_owned();
        out.push(Event::Calls(
            calls
                .iter()
                .map(|c| Call {
                    id: s(c, "id"),
                    name: s(c, "name"),
                    args: c["args"].clone(),
                })
                .collect(),
        ));
    }
    if let Some(ids) = m
        .pointer("/toolCallCancellation/ids")
        .and_then(Value::as_array)
    {
        let ids = ids.iter().filter_map(Value::as_str).map(str::to_owned);
        out.push(Event::Cancelled(ids.collect()));
    }
    if yes("/serverContent/interrupted") {
        out.push(Event::Interrupted);
    }
    if let Some(n) = m
        .pointer("/usageMetadata/promptTokenCount")
        .and_then(Value::as_u64)
    {
        out.push(Event::Tokens(n));
    }
    if yes("/serverContent/turnComplete") {
        out.push(Event::TurnDone);
    }
    out
}
