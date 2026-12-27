//! The real brains (PLAN.md, M4: two free candidates, chosen by numbers).
//! Both get the same instructions, tools and text; each call is one
//! self-contained request.

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::BoxFut;
use crate::action;
use crate::brain::{
    Brain, BrainError, CHECK_SYSTEM, CheckRequest, StepAnswer, Thought, Verdict, read_verdict,
    verdict_tool,
};

/// A Live model as the brain: a fresh connection per step (so its context
/// never grows), the screenshot and text sent as one turn (a video frame was
/// measured to be ignored), closed the moment the tool call arrives.
#[derive(Debug, Clone)]
pub struct LiveBrain {
    pub model: String,
    pub key: String,
    pub usage_file: PathBuf,
}

/// A Live step's tokens before its prompt, measured (live_cost test, after
/// the tools were compacted): Live's own, Buddy's instructions and tools.
const LIVE_FIXED_TOKENS: u64 = 5_700;
/// A window image sent in the turn, measured on Calculator.
const LIVE_IMAGE_TOKENS: u64 = 2_200;

impl Brain for LiveBrain {
    fn name(&self) -> String {
        format!("live:{}", self.model)
    }

    fn check<'a>(&'a self, req: &'a CheckRequest) -> BoxFut<'a, Result<Verdict, BrainError>> {
        Box::pin(async move {
            self.ask(
                CHECK_SYSTEM,
                vec![verdict_tool()],
                &req.prompt(),
                req.image.as_deref(),
            )
            .await
            .map(read_verdict)
        })
    }

    fn think<'a>(&'a self, t: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
        Box::pin(async move {
            self.ask(&t.system, t.tools.clone(), &t.text, t.image.as_deref())
                .await
        })
    }
}

impl LiveBrain {
    async fn ask(
        &self,
        system: &str,
        tools: Vec<Value>,
        text: &str,
        image: Option<&[u8]>,
    ) -> Result<StepAnswer, BrainError> {
        {
            let image = image.map(|p| ("image/png", p));
            let r = buddy_voice::probe_brain_step(
                &self.model,
                &self.key,
                &self.usage_file,
                system,
                action::upper_case_types(tools),
                text,
                image,
                "AUDIO",
                true,
                true,
            )
            .await;
            match r {
                Ok(s) => {
                    let n = |k: &str| {
                        s.usage
                            .as_ref()
                            .and_then(|u| u.get(k))
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                    };
                    // Live's usage report comes after the call, and now and
                    // then not within the grace: then the step is counted by
                    // an estimate from what was measured (live_cost test),
                    // so the token limit still holds.
                    let estimated = s.usage.is_none();
                    let (tokens_in, tokens_out) = if estimated {
                        tracing::warn!(target: "buddy::task", "no usage report from Live; tokens estimated");
                        (
                            LIVE_FIXED_TOKENS
                                + (text.len() as u64).div_ceil(4)
                                + if image.is_some() {
                                    LIVE_IMAGE_TOKENS
                                } else {
                                    0
                                },
                            (s.said.len() as u64).div_ceil(4) + 60,
                        )
                    } else {
                        (
                            n("promptTokenCount"),
                            n("responseTokenCount") + n("thoughtsTokenCount"),
                        )
                    };
                    Ok(StepAnswer {
                        call: s.calls.first().map(|c| (c.name.clone(), c.args.clone())),
                        said: s.said,
                        tokens_in,
                        tokens_out,
                        estimated,
                    })
                }
                Err(e) => Err(classify(&e.to_string())),
            }
        }
    }
}

/// A model through the Interactions API (stateless: store=false).
#[derive(Debug, Clone)]
pub struct InteractionsBrain {
    pub model: String,
    pub key: String,
    /// "low", "medium" or "high".
    pub thinking: String,
}

const INTERACTIONS: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";

impl Brain for InteractionsBrain {
    fn name(&self) -> String {
        self.model.clone()
    }

    fn check<'a>(&'a self, req: &'a CheckRequest) -> BoxFut<'a, Result<Verdict, BrainError>> {
        Box::pin(async move {
            self.ask(
                CHECK_SYSTEM,
                vec![verdict_tool()],
                &req.prompt(),
                req.image.as_deref(),
            )
            .await
            .map(read_verdict)
        })
    }

    fn think<'a>(&'a self, t: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
        Box::pin(async move {
            self.ask(&t.system, t.tools.clone(), &t.text, t.image.as_deref())
                .await
        })
    }
}

impl InteractionsBrain {
    async fn ask(
        &self,
        system: &str,
        tools: Vec<Value>,
        text: &str,
        image: Option<&[u8]>,
    ) -> Result<StepAnswer, BrainError> {
        {
            let mut input = vec![json!({"type": "text", "text": text})];
            if let Some(p) = image {
                input.push(json!({"type": "image", "mime_type": "image/png",
                    "data": base64::engine::general_purpose::STANDARD.encode(p)}));
            }
            let tools: Vec<Value> = tools
                .into_iter()
                .map(|mut t| {
                    t["type"] = json!("function");
                    t
                })
                .collect();
            let body = json!({
                "model": self.model,
                "store": false,
                "system_instruction": system,
                "input": input,
                "tools": tools,
                "generation_config": {"thinking_level": self.thinking},
            });
            let a = buddy_win::http::post_json(
                INTERACTIONS,
                &[("x-goog-api-key", &self.key)],
                body.to_string(),
                Duration::from_secs(45),
            )
            .await
            .map_err(|e| BrainError::Busy(e.to_string()))?;
            let v: Value = serde_json::from_str(&a.body).unwrap_or_default();
            if a.status != 200 {
                let msg = v
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("no message")
                    .to_owned();
                return Err(match a.status {
                    429 => BrainError::Quota(msg),
                    500 | 502 | 503 | 504 => BrainError::Busy(msg),
                    s => BrainError::Failed(format!("HTTP {s}: {msg}")),
                });
            }
            parse_interaction(&v)
        }
    }
}

/// The tool call and usage out of an Interactions response.
pub fn parse_interaction(v: &Value) -> Result<StepAnswer, BrainError> {
    let steps = v
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| BrainError::Failed("the answer had no steps".into()))?;
    let call = steps
        .iter()
        .find(|s| s["type"] == "function_call")
        .map(|c| {
            (
                c["name"].as_str().unwrap_or_default().to_owned(),
                c["arguments"].clone(),
            )
        });
    let said = steps
        .iter()
        .filter(|s| s["type"] == "model_output")
        .flat_map(|s| s["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|c| c["text"].as_str().map(str::to_owned))
        .collect::<Vec<_>>()
        .join(" ");
    let u = |k: &str| {
        v.pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Ok(StepAnswer {
        call,
        said,
        tokens_in: u("total_input_tokens"),
        tokens_out: u("total_output_tokens") + u("total_thought_tokens"),
        estimated: v.pointer("/usage").is_none(),
    })
}

/// A model behind the chat API most providers share, called as the others
/// are: one self-contained request per step.
#[derive(Debug, Clone)]
pub struct ChatBrain {
    pub provider: Provider,
    pub model: String,
    /// Empty: none is sent (a model on this PC needs none).
    pub key: String,
    /// See [`Provider::url`].
    pub url: String,
}

/// Who serves a `ChatBrain`'s model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Free for trying things out only, with nothing personal in it (its
    /// trial terms, read 2026-12-27).
    Nvidia,
    /// Models ending in ":free" cost nothing: 50 requests a day.
    OpenRouter,
    OpenAi,
    Groq,
    /// Any service that speaks the same API, at an address the person
    /// gives: one on this PC (Ollama, LM Studio) or elsewhere.
    Custom,
}

impl Provider {
    /// The provider and model of a brain written "provider:model".
    pub fn of(spec: &str) -> Option<(Self, &str)> {
        let (p, model) = spec.split_once(':')?;
        let p = match p {
            "nvidia" => Self::Nvidia,
            "openrouter" => Self::OpenRouter,
            "openai" => Self::OpenAi,
            "groq" => Self::Groq,
            "custom" => Self::Custom,
            _ => return None,
        };
        (!model.is_empty()).then_some((p, model))
    }

    /// Its key's name in the Credential Manager.
    pub fn id(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::OpenRouter => "openrouter",
            Self::OpenAi => "openai",
            Self::Groq => "groq",
            Self::Custom => "custom",
        }
    }

    /// Where its models answer; `custom` is the person's own address, with
    /// or without the last part.
    pub fn url(self, custom: &str) -> String {
        let base = match self {
            Self::Nvidia => "https://integrate.api.nvidia.com/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Groq => "https://api.groq.com/openai/v1",
            Self::Custom => custom.trim().trim_end_matches('/'),
        };
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        format!("{base}/chat/completions")
    }
}

/// How long a chat model may take for one step: it thinks before it answers.
const CHAT_WITHIN: Duration = Duration::from_secs(90);

impl Brain for ChatBrain {
    fn name(&self) -> String {
        format!("{}:{}", self.provider.id(), self.model)
    }

    fn check<'a>(&'a self, req: &'a CheckRequest) -> BoxFut<'a, Result<Verdict, BrainError>> {
        Box::pin(async move {
            self.ask(
                CHECK_SYSTEM,
                vec![verdict_tool()],
                &req.prompt(),
                req.image.as_deref(),
            )
            .await
            .map(read_verdict)
        })
    }

    fn think<'a>(&'a self, t: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
        Box::pin(async move {
            self.ask(&t.system, t.tools.clone(), &t.text, t.image.as_deref())
                .await
        })
    }
}

/// Said in place of a picture to a model that takes words only.
const NO_PICTURE: &str =
    "\n(There is a picture, but you can't be shown pictures: go by the text.)\n";

/// Whether the service refused because the model takes no pictures.
fn sees_nothing(e: &BrainError) -> bool {
    matches!(e, BrainError::Failed(m) if m.to_lowercase().contains("image input"))
}

impl ChatBrain {
    async fn ask(
        &self,
        system: &str,
        tools: Vec<Value>,
        text: &str,
        image: Option<&[u8]>,
    ) -> Result<StepAnswer, BrainError> {
        if image.is_some() {
            match self.send(system, tools.clone(), text, image).await {
                Err(e) if sees_nothing(&e) => {
                    let text = format!("{text}{NO_PICTURE}");
                    return self.send(system, tools, &text, None).await;
                }
                r => return r,
            }
        }
        self.send(system, tools, text, None).await
    }

    async fn send(
        &self,
        system: &str,
        tools: Vec<Value>,
        text: &str,
        image: Option<&[u8]>,
    ) -> Result<StepAnswer, BrainError> {
        let bearer = format!("Bearer {}", self.key);
        let headers: &[(&str, &str)] = if self.key.is_empty() {
            &[]
        } else {
            &[("Authorization", &bearer)]
        };
        let mut body = chat_body(&self.model, system, tools, text, image);
        // OpenAI's newer models take the limit under this name only.
        if self.provider == Provider::OpenAi
            && let Some(o) = body.as_object_mut()
            && let Some(n) = o.remove("max_tokens")
        {
            o.insert("max_completion_tokens".into(), n);
        }
        let a = buddy_win::http::post_json(&self.url, headers, body.to_string(), CHAT_WITHIN)
            .await
            .map_err(|e| BrainError::Busy(e.to_string()))?;
        read_chat(a.status, &a.body)
    }
}

fn chat_body(
    model: &str,
    system: &str,
    tools: Vec<Value>,
    text: &str,
    image: Option<&[u8]>,
) -> Value {
    let content = match image {
        None => json!(text),
        Some(png) => json!([
            {"type": "text", "text": text},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(png))}}
        ]),
    };
    let tools: Vec<Value> = tools
        .into_iter()
        .map(|t| json!({"type": "function", "function": t}))
        .collect();
    json!({
        "model": model,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": content}],
        "tools": tools,
        "tool_choice": "auto",
        "max_tokens": 8192,
    })
}

/// A chat answer: its first tool call, or why there is none.
fn read_chat(status: u16, body: &str) -> Result<StepAnswer, BrainError> {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    // Some providers answer 200 and put the failure inside.
    let inner = v.pointer("/error/code").and_then(Value::as_u64);
    let code = match (status, inner) {
        (200, Some(c)) => c,
        (200, None) if v.get("error").is_some() => 500,
        (s, _) => u64::from(s),
    };
    if code != 200 {
        let said = ["/error/message", "/detail", "/message"]
            .iter()
            .find_map(|p| v.pointer(p).and_then(Value::as_str))
            .unwrap_or("no message");
        // What the model's own host said, where the service passes it on.
        let raw = v.pointer("/error/metadata/raw").map(|r| match r {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
        let said = match raw.filter(|r| !r.is_empty()) {
            Some(r) => format!("{said}: {}", r.chars().take(300).collect::<String>()),
            None => said.to_owned(),
        };
        return Err(match code {
            429 => BrainError::Quota(said),
            408 | 500 | 502 | 503 | 504 => BrainError::Busy(said),
            401 | 403 => BrainError::Failed(format!("the key wasn't accepted: {said}")),
            c => BrainError::Failed(format!("HTTP {c}: {said}")),
        });
    }
    let m = v
        .pointer("/choices/0/message")
        .ok_or_else(|| BrainError::Failed("the answer had no message".into()))?;
    let call = m.pointer("/tool_calls/0/function").map(|f| {
        // The arguments come as JSON in a text, now and then as JSON itself.
        let args = match &f["arguments"] {
            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            other => other.clone(),
        };
        (f["name"].as_str().unwrap_or_default().to_owned(), args)
    });
    let u = |k: &str| {
        v.pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Ok(StepAnswer {
        call,
        said: m["content"].as_str().unwrap_or_default().to_owned(),
        tokens_in: u("prompt_tokens"),
        tokens_out: u("completion_tokens"),
        estimated: v.pointer("/usage/prompt_tokens").is_none(),
    })
}

/// Two brains at work: one decides, the other judges the results and weighs
/// the risks. The one that decides never marks its own work, and a free
/// limit counted per day goes to deciding alone.
pub struct PairBrain {
    pub decides: Box<dyn Brain>,
    pub checks: Box<dyn Brain>,
}

impl std::fmt::Debug for PairBrain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PairBrain({})", self.name())
    }
}

impl Brain for PairBrain {
    fn name(&self) -> String {
        format!("{}+{}", self.decides.name(), self.checks.name())
    }

    fn check<'a>(&'a self, req: &'a CheckRequest) -> BoxFut<'a, Result<Verdict, BrainError>> {
        self.checks.check(req)
    }

    fn think<'a>(&'a self, t: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
        self.decides.think(t)
    }

    fn weigh<'a>(&'a self, t: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
        self.checks.weigh(t)
    }
}

/// A Live failure, sorted: worth retrying, out of quota, or broken.
fn classify(e: &str) -> BrainError {
    let l = e.to_lowercase();
    if l.contains("quota") || l.contains("resource_exhausted") || l.contains("429") {
        BrainError::Quota(e.to_owned())
    } else if l.contains("unavailable")
        || l.contains("overloaded")
        || l.contains("high demand")
        || l.contains("timeout")
        || l.contains("no answer")
        || l.contains("1011")
        || l.contains("1013")
        || l.contains("could not connect")
    {
        BrainError::Busy(e.to_owned())
    } else {
        BrainError::Failed(e.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_call_and_usage_from_an_interaction() {
        let v = json!({"steps": [
            {"type": "thought", "signature": "x"},
            {"type": "function_call", "id": "1", "name": "act", "arguments": {"control": 44, "verb": "select"}}
        ], "usage": {"total_input_tokens": 3747, "total_output_tokens": 35, "total_thought_tokens": 5}});
        let a = parse_interaction(&v).unwrap();
        assert_eq!(a.call.unwrap().1["control"], 44);
        assert_eq!((a.tokens_in, a.tokens_out), (3747, 40));
    }

    #[test]
    fn a_chat_model_is_asked_and_read() {
        assert_eq!(
            Provider::of("nvidia:moonshotai/kimi-k3.1-pro"),
            Some((Provider::Nvidia, "moonshotai/kimi-k3.1-pro"))
        );
        // A model's own name may hold a colon; other brains aren't these.
        assert_eq!(
            Provider::of("openrouter:z-ai/glm-5.3:free"),
            Some((Provider::OpenRouter, "z-ai/glm-5.3:free"))
        );
        // The person's own address, however much of it they gave.
        for given in [
            "http://localhost:11434/v1",
            "http://localhost:11434/v1/",
            "http://localhost:11434/v1/chat/completions",
        ] {
            assert_eq!(
                Provider::Custom.url(given),
                "http://localhost:11434/v1/chat/completions"
            );
        }
        for other in ["live:gemini-4-live", "gemini-3.8-flash", "nvidia:"] {
            assert_eq!(Provider::of(other), None, "{other}");
        }

        let tool = json!({"name": "act", "description": "d", "parameters": {"type": "object"}});
        let b = chat_body("m", "rules", vec![tool.clone()], "the screen", None);
        assert_eq!(
            b["messages"][0],
            json!({"role": "system", "content": "rules"})
        );
        assert_eq!(b["messages"][1]["content"], "the screen");
        assert_eq!(b["tools"][0]["function"], tool);
        let b = chat_body("m", "rules", vec![], "the screen", Some(&[1, 2, 3]));
        assert_eq!(
            b["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AQID"
        );

        // The arguments as text, and as JSON itself.
        for args in [json!("{\"control\": 44}"), json!({"control": 44})] {
            let a = read_chat(
                200,
                &json!({"choices": [{"message": {"content": null, "tool_calls": [
                    {"function": {"name": "act", "arguments": args}}]}}],
                    "usage": {"prompt_tokens": 2100, "completion_tokens": 30}})
                .to_string(),
            )
            .unwrap();
            let (name, args) = a.call.unwrap();
            assert_eq!((name.as_str(), &args["control"]), ("act", &json!(44)));
            assert_eq!((a.tokens_in, a.tokens_out, a.estimated), (2100, 30, false));
        }
        let words = json!({"choices": [{"message": {"content": "I can't"}}]}).to_string();
        let a = read_chat(200, &words).unwrap();
        assert!(a.call.is_none() && a.said == "I can't" && a.estimated);
    }

    /// Says its name to whatever it is asked.
    struct Named(&'static str);

    impl Brain for Named {
        fn name(&self) -> String {
            self.0.into()
        }
        fn check<'a>(&'a self, _: &'a CheckRequest) -> BoxFut<'a, Result<Verdict, BrainError>> {
            Box::pin(async { Err(BrainError::Failed(self.0.into())) })
        }
        fn think<'a>(&'a self, _: &'a Thought) -> BoxFut<'a, Result<StepAnswer, BrainError>> {
            Box::pin(async { Err(BrainError::Failed(self.0.into())) })
        }
    }

    #[tokio::test]
    async fn of_two_brains_one_decides_and_the_other_checks() {
        let pair = PairBrain {
            decides: Box::new(Named("a")),
            checks: Box::new(Named("b")),
        };
        assert_eq!(pair.name(), "a+b");
        let t = Thought::default();
        let who = |e: BrainError| e.to_string().chars().last();
        assert_eq!(who(pair.think(&t).await.unwrap_err()), Some('a'));
        assert_eq!(who(pair.weigh(&t).await.unwrap_err()), Some('b'));
        let asked = pair.check(&CheckRequest::default()).await;
        assert_eq!(who(asked.unwrap_err()), Some('b'));
    }

    #[test]
    fn a_chat_models_failures_are_sorted() {
        let err = |status, body: &str| read_chat(status, body).unwrap_err();
        let says = r#"{"error": {"message": "slow down", "code": 429}}"#;
        assert!(matches!(err(429, says), BrainError::Quota(m) if m == "slow down"));
        assert!(
            matches!(err(200, says), BrainError::Quota(_)),
            "inside a 200"
        );
        let host = r#"{"error": {"message": "Provider returned error", "code": 429, "metadata": {"raw": "try later"}}}"#;
        assert!(matches!(err(429, host), BrainError::Quota(m) if m.ends_with("try later")));
        let blind =
            r#"{"error": {"message": "No endpoints found that support image input", "code": 404}}"#;
        assert!(sees_nothing(&err(404, blind)));
        assert!(!sees_nothing(&err(404, "{}")) && !sees_nothing(&err(429, says)));
        assert!(matches!(err(503, ""), BrainError::Busy(_)));
        assert!(matches!(err(401, "Unauthorized"), BrainError::Failed(m) if m.contains("key")));
        assert!(matches!(err(404, "{}"), BrainError::Failed(_)));
        assert!(matches!(err(200, "not json"), BrainError::Failed(_)));
    }

    #[test]
    fn live_failures_are_sorted() {
        assert!(matches!(
            classify("Gemini closed the connection (code 1011): quota exceeded"),
            BrainError::Quota(_)
        ));
        assert!(matches!(
            classify("no answer from Gemini within 30s (answering)"),
            BrainError::Busy(_)
        ));
        assert!(matches!(
            classify("Gemini closed the connection (code 1007): invalid argument"),
            BrainError::Failed(_)
        ));
    }
}
