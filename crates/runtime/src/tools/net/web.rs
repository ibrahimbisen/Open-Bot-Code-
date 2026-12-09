//! `web_search` and `read_video`.
//!
//! - `web_search` (`#handleCodeBotTool`): `webSearchToolSchema` parsed with `reportInput`, then `hooks.searchWeb`.
//!   The tool is correctable: a bad argument or a failed search becomes a worded, redacted failure. The search itself
//!   is [`SideSearch`], the port of `AgentService.#searchWeb` (a Codex side session without tools; its error texts).
//! - `read_video` (`#readVideo`): `readVideoToolSchema` parsed with `reportInput`, then the video reader host
//!   (`main/video-reader.ts`: yt-dlp, the decoder window and the transcriber stay with the app, behind [`VideoReader`]).
//!
//! Both race the provider request: once it is cancelled, nothing answers.

use super::validate::HttpUrl;
use super::{
    BoxFuture, NetCtx, NetHandler, args_or_empty, json_text, profile_tool_error_message,
    source_text,
};
use crate::tools::zod::{S, Seg};
use crate::tools::{HandlerResult, ToolError, tool_failure, tool_text};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const READ_VIDEO_DEFAULT_FRAMES: u32 = 6;
const READ_VIDEO_MAX_FRAMES: f64 = 12.0;
const READ_VIDEO_URL_MAX: usize = 4_096;
const READ_VIDEO_URL_ERROR: &str = "Use an http or https link.";
const NO_VIDEO_READER: &str =
    "This CodeBot cannot read videos. Use codebot_browser to read the page.";
const WEB_SEARCH_QUERY_MAX: usize = 1_000;

/// One still frame of a video.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoFrame {
    pub seconds: f64,
    pub image_url: String,
}

/// `VideoReading`. `details` holds the other members (title, uploader, pageUrl, durationSeconds, uploadDate, viewCount,
/// likeCount, commentCount, description, transcript) in the reader's order: the answer is their JSON as given.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoReading {
    pub details: Map<String, Value>,
    pub transcript_note: Option<String>,
    pub frames_note: Option<String>,
    pub frames: Vec<VideoFrame>,
}

impl VideoReading {
    /// A reading from the JSON of the TypeScript `VideoReading`.
    pub fn from_json(value: &Value) -> Option<VideoReading> {
        let object = value.as_object()?;
        let note = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
        let frames = object
            .get("frames")
            .and_then(Value::as_array)?
            .iter()
            .map(|frame| {
                Some(VideoFrame {
                    seconds: frame.get("seconds")?.as_f64()?,
                    image_url: frame.get("imageUrl")?.as_str()?.to_string(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let details = object
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "frames" | "transcriptNote" | "framesNote"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Some(VideoReading {
            details,
            transcript_note: note("transcriptNote"),
            frames_note: note("framesNote"),
            frames,
        })
    }
}

/// What the web tools need from the app.
pub trait WebHost: Send + Sync {
    /// `hooks.searchWeb(agentId, query)`: the answer text, or the message of the `ToolOperationFailed`.
    fn search_web<'a>(
        &'a self,
        agent_id: &'a str,
        query: &'a str,
    ) -> BoxFuture<'a, Result<String, String>>;
    /// Whether the app has a video reader (`options.videoReader`).
    fn has_video_reader(&self) -> bool;
    /// `videoReader.read({ url, frames })`: the reading, or the reason of `VideoReadFailed`.
    fn read_video<'a>(
        &'a self,
        url: &'a str,
        frames: u32,
    ) -> BoxFuture<'a, Result<VideoReading, String>>;
    /// `hooks.redactMcp`.
    fn redact_mcp(&self, text: &str) -> String;
}

pub struct WebTools {
    host: Arc<dyn WebHost>,
}

impl WebTools {
    pub fn new(host: Arc<dyn WebHost>) -> Self {
        Self { host }
    }

    async fn web_search(&self, ctx: &NetCtx<'_>) -> HandlerResult {
        let schema = S::strict(vec![("query", S::trimmed(1, WEB_SEARCH_QUERY_MAX))]);
        let args = schema
            .safe_parse(Some(&args_or_empty(ctx.call)))
            .map_err(ToolError::Invalid)?;
        let query = args["query"].as_str().unwrap_or_default();
        let answer = self
            .host
            .search_web(ctx.sender(), query)
            .await
            .map_err(ToolError::Failed)?;
        Ok(Some(tool_text(&answer)))
    }

    async fn read_video(&self, ctx: &NetCtx<'_>) -> HandlerResult {
        let (url, frames) = match parse_read_video(ctx.call.arguments.as_ref()) {
            Ok(parsed) => parsed,
            Err(issues) => {
                return Ok(Some(tool_failure(&profile_tool_error_message(
                    &issues, true,
                ))));
            }
        };
        if !self.host.has_video_reader() {
            return Ok(Some(tool_failure(NO_VIDEO_READER)));
        }
        match self.host.read_video(&url, frames).await {
            Err(reason) => Ok(Some(tool_failure(&self.host.redact_mcp(&reason)))),
            Ok(reading) => Ok(Some(self.video_answer(reading))),
        }
    }

    fn video_answer(&self, reading: VideoReading) -> Value {
        let redact = |note: Option<String>| {
            note.map_or(Value::Null, |n| Value::String(self.host.redact_mcp(&n)))
        };
        let mut body = reading.details;
        body.insert("transcriptNote".into(), redact(reading.transcript_note));
        body.insert("framesNote".into(), redact(reading.frames_note));
        body.insert(
            "frameSeconds".into(),
            Value::Array(
                reading
                    .frames
                    .iter()
                    .map(|f| js_number(f.seconds))
                    .collect(),
            ),
        );
        let mut items =
            vec![json!({ "type": "inputText", "text": json_text(&Value::Object(body)) })];
        items.extend(
            reading
                .frames
                .into_iter()
                .map(|frame| json!({ "type": "inputImage", "imageUrl": frame.image_url })),
        );
        json!({ "success": true, "contentItems": items })
    }
}

/// A number as `JSON.stringify` writes it (integers without a fraction).
fn js_number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_991.0 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

/// `readVideoToolSchema.safeParse(arguments, { reportInput: true })`: the URL and the frame count (default 6).
pub fn parse_read_video(
    arguments: Option<&Value>,
) -> Result<(String, u32), Vec<crate::tools::zod::Issue>> {
    let shape = S::strict(vec![
        ("url", S::Any),
        (
            "frames",
            S::Num {
                int: true,
                gt: None,
                gte: Some(0.0),
                max: Some(READ_VIDEO_MAX_FRAMES),
            }
            .opt(),
        ),
    ]);
    // zod checks the keys in shape order, then reports unknown keys: the URL issues come first.
    let mut issues = Vec::new();
    let object = arguments.and_then(Value::as_object);
    let url = object.and_then(|o| {
        HttpUrl {
            max: READ_VIDEO_URL_MAX,
            error: Some(READ_VIDEO_URL_ERROR),
        }
        .check(o.get("url"), &[Seg::Key("url".into())], &mut issues)
    });
    match shape.safe_parse(arguments) {
        Ok(parsed) if issues.is_empty() => {
            let frames = parsed
                .get("frames")
                .and_then(Value::as_f64)
                .map_or(READ_VIDEO_DEFAULT_FRAMES, |f| f as u32);
            Ok((url.unwrap_or_default(), frames))
        }
        Ok(_) => Err(issues),
        Err(rest) => {
            if object.is_some() {
                issues.extend(rest);
                Err(issues)
            } else {
                Err(rest)
            }
        }
    }
}

impl NetHandler for WebTools {
    fn tools(&self) -> Vec<&'static str> {
        vec!["web_search", "read_video"]
    }

    fn correctable(&self, tool: &str) -> bool {
        tool == "web_search"
    }

    fn reports_input(&self, tool: &str) -> bool {
        tool == "web_search"
    }

    fn races_abort(&self, _tool: &str) -> bool {
        true
    }

    fn handle<'a>(&'a self, ctx: NetCtx<'a>) -> BoxFuture<'a, HandlerResult> {
        Box::pin(async move {
            match ctx.call.tool.as_str() {
                "web_search" => self.web_search(&ctx).await,
                "read_video" => self.read_video(&ctx).await,
                _ => Ok(None),
            }
        })
    }
}

/// Why a side generation failed (`generateTextWithoutTools` in a profile client slot).
#[derive(Debug, Clone, PartialEq)]
pub enum GenerationFailure {
    /// `createProfileClient("codex")` threw.
    ClientUnavailable,
    /// `GenerationUsageLimitError`.
    UsageLimit,
    /// Any other failure (logged by the app).
    Other(String),
}

/// What `AgentService.#searchWeb` reads.
pub trait SideSearchPorts: Send + Sync {
    /// The agent is in `listAgents()`.
    fn agent_exists(&self, agent_id: &str) -> bool;
    /// The service is stopping.
    fn stopping(&self) -> bool;
    /// `profileClients.hasSpare()`.
    fn has_spare(&self) -> bool;
    /// `providers.ensureProvider("codex")`.
    fn ensure_codex(&self) -> BoxFuture<'_, Result<(), String>>;
    /// `#sideCodexModel()`: the id of the side model.
    fn side_codex_model(&self) -> Option<String>;
    /// Create the Codex profile client and run the search on it in a profile client slot.
    fn generate<'a>(
        &'a self,
        agent_id: &'a str,
        model: &'a str,
        query: &'a str,
    ) -> BoxFuture<'a, Result<String, GenerationFailure>>;
}

/// The port of `AgentService.#searchWeb`: the order of the checks and their texts.
pub struct SideSearch<P: SideSearchPorts> {
    ports: P,
}

impl<P: SideSearchPorts> SideSearch<P> {
    pub fn new(ports: P) -> Self {
        Self { ports }
    }

    pub fn ports(&self) -> &P {
        &self.ports
    }

    /// Search the web for `agent_id`: the answer, or the message of the failure.
    pub async fn search(&self, agent_id: &str, query: &str) -> Result<String, String> {
        let failed = |key: &str| Err(source_text(key, &[]));
        if !self.ports.agent_exists(agent_id) {
            return failed("error.agent.gone");
        }
        if self.ports.stopping() {
            return failed("error.backend.shuttingDown");
        }
        if !self.ports.has_spare() {
            return failed("error.agent.webSearchBusy");
        }
        if self.ports.ensure_codex().await.is_err() {
            return failed("error.agent.webSearchSignIn");
        }
        if self.ports.stopping() {
            return failed("error.backend.shuttingDown");
        }
        if !self.ports.has_spare() {
            return failed("error.agent.webSearchBusy");
        }
        let Some(model) = self.ports.side_codex_model() else {
            return failed("error.provider.noModel");
        };
        match self.ports.generate(agent_id, &model, query).await {
            Ok(answer) => Ok(answer),
            Err(GenerationFailure::ClientUnavailable) => failed("error.agent.webSearchSignIn"),
            Err(GenerationFailure::UsageLimit) => failed("error.provider.usageLimitReached"),
            Err(GenerationFailure::Other(_)) => failed("error.agent.webSearchFailed"),
        }
    }
}
