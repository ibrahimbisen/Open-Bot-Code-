//! `agentAttachments` and `attachmentImports` (`src/main/ipc/attachment-handlers.ts`, `src/main/file-preview.ts`):
//! importing and choosing attachments (on this computer through the agent service, on another server by uploading the
//! files), the draft attachments, the workspace folders, and the file previews with their preview pages
//! ([`super::preview_pages`]).
//!
//! Bytes cross the bridge as JSON arrays of numbers (a `Uint8Array` of the TypeScript contracts): the `bytes` of an
//! imported file and of a preview.
//!
//! Not here yet (they need shell effects the core does not have: `shell.openPath`, `shell.showItemInFolder`, the
//! Downloads folder, and `mailbox.resolveAttachment`): `agent:open-attachment`, `agent:open-shared-file`,
//! `agent:open-workspace-file`, `agent:download-attachments`.
use super::inputs::{self, Checked, IDENTIFIER, LOCAL_SERVER_ID, require_string};
use super::preview_pages::{self, CHAT_VISUAL_PAGE_LIMIT, FILE_BYTES, FilePreviewPages};
use super::texts::source_text;
use super::Failure;
use codebot_agent_host::mailbox::names::{
    DOCX_MIME_TYPE, XLSX_MIME_TYPE, attachment_file_extension, attachment_mime_type_for_name,
    is_supported_attachment_name, playable_media_kind,
};
use codebot_app_services::servers::RemoteRequestInit;
use codebot_app_services::{AppServices, ServiceError};
use codebot_runtime::js_text::utf16_len;
use codebot_servers::urls::encode_uri_component;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The channels of this module.
pub const METHODS: &[&str] = &[
    "agent:import-attachments",
    "agent:import-attachment-data",
    "agent:choose-attachments",
    "agent:discard-draft-attachment",
    "agent:stop-attachment-download",
    "agent:list-workspace-directory",
    "agent:preview-shared-file",
    "agent:preview-workspace-file",
    "agent:release-file-preview",
    "agent:add-preview-page",
];

/// `INPUT_LIMITS`.
const ATTACHMENTS: usize = 10;
const ATTACHMENT_NAME: usize = 255;
const MIME_TYPE: usize = 255;
const PATH: usize = 4_096;
/// `ATTACHMENT_LIMITS.totalBytes`.
const TOTAL_BYTES: usize = 250 * 1024 * 1024;
/// `WORKSPACE_DIRECTORY_LIMIT`.
const WORKSPACE_DIRECTORY_LIMIT: usize = 500;

const IMAGE: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif"];
const MEDIA: &[&str] = &["mp3", "mov"];
const ARCHIVE: &[&str] = &["zip"];
const MP4: &[&str] = &["mp4"];
const SVG: &[&str] = &["svg"];
/// `CONTEXT_ATTACHMENT_EXTENSIONS`, in order (the dialog filter lists `ATTACHMENT_FILE_EXTENSIONS`).
const CONTEXT: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "txt", "md", "markdown", "csv",
    "json", "jsonl", "log", "xml", "yaml", "yml", "bash", "c", "cc", "conf", "cpp", "cs", "css", "cts", "env", "eml",
    "fish", "go", "gradle", "h", "hpp", "htm", "html", "ini", "ipynb", "java", "js", "jsx", "kt", "kts", "lock", "mjs",
    "mts", "php", "properties", "ps1", "py", "rb", "rs", "scala", "sh", "sql", "svelte", "swift", "toml", "ts", "tsx",
    "tex", "vue", "zsh",
];
/// `SUPPORTED_ATTACHMENT_DESCRIPTION`.
const SUPPORTED_DESCRIPTION: &str =
    "images, MP3 audio, MOV or MP4 video, ZIP archives, PDF, Office documents, EML, text, Markdown, data, or source files";

/// `TEAM_*_ATTACHMENTS_CAPABILITY`, `WORKSPACE_DIRECTORY_CAPABILITY`.
const MEDIA_CAPABILITY: &str = "media-attachments";
const EML_CAPABILITY: &str = "eml-attachments";
const ZIP_CAPABILITY: &str = "zip-attachments";
const MP4_CAPABILITY: &str = "mp4-attachments";
const SVG_CAPABILITY: &str = "svg-attachments";
const ANY_FILE_CAPABILITY: &str = "any-file-attachments";
const WORKSPACE_DIRECTORY_CAPABILITY: &str = "workspace-directory-v1";
const WORKSPACE_DIRECTORY_ROUTE: &str = "/v1/workspace-directory";

/// A file to upload or import: `{ name, mimeType, bytes }`.
#[derive(Debug, Clone, PartialEq)]
struct FileData {
    name: String,
    mime_type: String,
    bytes: Vec<u8>,
}

impl FileData {
    fn to_value(&self) -> Value {
        json!({ "name": self.name, "mimeType": self.mime_type, "bytes": self.bytes })
    }
}

/// `ImportAttachmentsInput`.
#[derive(Debug, Clone, PartialEq)]
struct Import {
    paths: Vec<String>,
    data: Vec<FileData>,
    request_id: Option<String>,
}

/// A `Uint8Array` as the bridge carries it: an array of numbers from 0 to 255.
fn bytes_of(value: Option<&Value>) -> Option<Vec<u8>> {
    value?.as_array()?.iter().map(|byte| byte.as_u64().filter(|byte| *byte <= 255).map(|byte| byte as u8)).collect()
}

fn too_many() -> String {
    source_text("error.attachment.tooMany", &[("limit", &ATTACHMENTS.to_string())])
}

/// `parseImportAttachments`.
fn parse_import(value: &Value) -> Checked<Import> {
    let record = inputs::object(value).ok_or("Invalid attachment import.")?;
    let (Some(paths), Some(data)) = (record.get("paths").and_then(Value::as_array), record.get("data").and_then(Value::as_array))
    else {
        return Err("Invalid attachment import.".into());
    };
    if paths.len() + data.len() > ATTACHMENTS {
        return Err(too_many());
    }
    let paths = paths
        .iter()
        .map(|path| path.as_str().filter(|path| !path.is_empty() && utf16_len(path) <= PATH).map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or("Invalid attachment path.")?;
    let data = data
        .iter()
        .map(|item| {
            let name = item.get("name").and_then(Value::as_str).filter(|name| utf16_len(name) <= ATTACHMENT_NAME)?;
            let mime_type = item.get("mimeType").and_then(Value::as_str).filter(|mime| utf16_len(mime) <= MIME_TYPE)?;
            let bytes = bytes_of(item.get("bytes"))?;
            Some(FileData { name: name.to_owned(), mime_type: mime_type.to_owned(), bytes })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("Invalid attachment data.")?;
    let request_id = match record.get("requestId") {
        None => None,
        Some(id) => Some(require_string(Some(id), "requestId", IDENTIFIER)?),
    };
    Ok(Import { paths, data, request_id })
}

/// `parseAttachmentData`.
fn parse_data(value: &Value) -> Checked<Import> {
    if !value.is_array() {
        return Err("Invalid attachment data.".into());
    }
    parse_import(&json!({ "paths": [], "data": value })).map(|import| Import { request_id: None, ..import })
}

/// `parseChooseAttachments`: `"all"` or `"images"`.
fn parse_choose(value: &Value) -> Checked<String> {
    match value.get("filter").and_then(Value::as_str) {
        Some(filter @ ("all" | "images")) if value.is_object() => Ok(filter.to_owned()),
        _ => Err("Invalid attachment picker filter.".into()),
    }
}

/// `parseFileAction`.
fn file_action(value: Option<&Value>) -> Checked<String> {
    match value {
        None => Ok("open".into()),
        Some(Value::String(action)) if ["open", "reveal", "download"].contains(&action.as_str()) => Ok(action.clone()),
        _ => Err("Invalid file action.".into()),
    }
}

/// `parseOpenWorkspaceFile` (also the input of `listWorkspaceDirectory`): `{ agentId, path, action }`.
fn parse_workspace_file(value: &Value) -> Checked<Value> {
    let record = inputs::object(value).ok_or("Invalid workspace file request.")?;
    Ok(json!({
        "agentId": require_string(record.get("agentId"), "agentId", IDENTIFIER)?,
        "path": require_string(record.get("path"), "path", PATH)?,
        "action": file_action(record.get("action"))?,
    }))
}

/// `optionalPreviewByteLimit`.
fn max_bytes(value: Option<&Value>) -> Checked<Option<usize>> {
    match value {
        None => Ok(None),
        Some(limit) => limit
            .as_f64()
            .filter(|limit| limit.fract() == 0.0 && (1.0..=FILE_BYTES as f64).contains(limit))
            .map(|limit| Some(limit as usize))
            .ok_or_else(|| "Invalid preview size limit.".to_owned()),
    }
}

/// `parsePreviewSharedFile`: `{ path, action, maxBytes? }`.
fn parse_preview_shared(value: &Value) -> Checked<Value> {
    let record = inputs::object(value).ok_or("Invalid shared file request.")?;
    let mut parsed = json!({
        "path": require_string(record.get("path"), "path", PATH)?,
        "action": file_action(record.get("action"))?,
    });
    if let Some(limit) = max_bytes(record.get("maxBytes"))? {
        parsed["maxBytes"] = json!(limit);
    }
    Ok(parsed)
}

/// `parsePreviewWorkspaceFile`: the workspace file, `maxBytes?` and `exactPath` (only `true` is kept).
fn parse_preview_workspace(value: &Value) -> Checked<Value> {
    let record = inputs::object(value).ok_or("Invalid workspace file request.")?;
    let mut parsed = parse_workspace_file(value)?;
    if let Some(limit) = max_bytes(record.get("maxBytes"))? {
        parsed["maxBytes"] = json!(limit);
    }
    if record.get("exactPath") == Some(&Value::Bool(true)) {
        parsed["exactPath"] = json!(true);
    }
    Ok(parsed)
}

/// `node:path` `basename` of a POSIX path (the TypeScript handlers run with the platform's `basename`).
fn basename(path: &str) -> String {
    Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn has_extension(name: &str, list: &[&str]) -> bool {
    attachment_file_extension(name).is_some_and(|extension| list.contains(&extension.as_str()))
}

/// `supportedAttachmentExtensions(support)`.
fn supported_extensions(eml: bool, media: bool, zip: bool, mp4: bool, svg: bool) -> Vec<&'static str> {
    [IMAGE, MEDIA, ARCHIVE, MP4, SVG, CONTEXT]
        .concat()
        .into_iter()
        .filter(|extension| {
            (eml || *extension != "eml")
                && (media || !MEDIA.contains(extension))
                && (zip || !ARCHIVE.contains(extension))
                && (mp4 || !MP4.contains(extension))
                && (svg || !SVG.contains(extension))
        })
        .collect()
}

/// `filePreviewKindForFile(name, mimeType)`.
fn preview_kind(name: &str, mime_type: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".markdown") {
        return "markdown";
    }
    if mime_type.starts_with("image/") {
        return "image";
    }
    if mime_type == "application/pdf" {
        return "pdf";
    }
    if mime_type == XLSX_MIME_TYPE {
        return "spreadsheet";
    }
    if mime_type == DOCX_MIME_TYPE {
        return "document";
    }
    if let Some(media) = playable_media_kind(mime_type) {
        return media;
    }
    if mime_type.starts_with("text/") || mime_type == "application/json" || mime_type == "message/rfc822" {
        return "text";
    }
    "none"
}

/// `FilePreview`: `{ name, size, mimeType, previewKind, bytes, pageUrl? }`.
fn preview(name: &str, size: u64, mime_type: &str, kind: &str, bytes: Option<&[u8]>, page: Option<String>) -> Value {
    let mut preview = json!({ "name": name, "size": size, "mimeType": mime_type, "previewKind": kind, "bytes": bytes });
    if let Some(page) = page {
        preview["pageUrl"] = json!(page);
    }
    preview
}

/// `filePreviewFromBytes(name, bytes, generation)`.
fn preview_from_bytes(pages: &FilePreviewPages, name: &str, bytes: &[u8], generation: u64) -> Result<Value, Failure> {
    if bytes.len() > FILE_BYTES {
        return Err(Failure::plain(source_text("error.attachment.previewTooLarge", &[])));
    }
    let mime_type = attachment_mime_type_for_name(name);
    let kind = preview_kind(name, mime_type);
    if kind == "none" {
        return Ok(preview(name, bytes.len() as u64, mime_type, kind, None, None));
    }
    let page = pages.add(mime_type, bytes, generation, None);
    Ok(preview(name, bytes.len() as u64, mime_type, kind, Some(bytes), page))
}

/// `localFilePreview(path, name, size, generation, maxBytes)`.
async fn local_preview(
    pages: &FilePreviewPages,
    path: PathBuf,
    name: &str,
    size: u64,
    generation: u64,
    max_bytes: Option<usize>,
) -> Result<Value, Failure> {
    let mime_type = attachment_mime_type_for_name(name);
    let limit = max_bytes.unwrap_or(FILE_BYTES).min(FILE_BYTES) as u64;
    let kind = if size > limit { "none" } else { preview_kind(name, mime_type) };
    if kind == "none" {
        return Ok(preview(name, size, mime_type, kind, None, None));
    }
    let visual = preview_pages::is_chat_visual_mime_type(mime_type);
    let (bytes, folder) = tokio::task::spawn_blocking(move || {
        let bytes = read_bounded(&path, FILE_BYTES, "error.attachment.previewTooLarge");
        let folder = if visual { preview_pages::page_folder(&path) } else { None };
        (bytes, folder)
    })
    .await
    .map_err(|error| Failure::plain(error.to_string()))?;
    let bytes = bytes?;
    let page = pages.add(mime_type, &bytes, generation, folder);
    Ok(preview(name, size, mime_type, kind, Some(&bytes), page))
}

/// `isWorkspaceDirectory` (`decodeWorkspaceDirectory`).
fn decode_workspace_directory(value: &Value) -> Result<Value, String> {
    let bounded = |field: &Value, maximum: usize| field.as_str().is_some_and(|text| utf16_len(text) <= maximum);
    let entry = |entry: &Value| {
        entry.is_object()
            && bounded(&entry["name"], 1_024)
            && bounded(&entry["path"], PATH)
            && matches!(entry["kind"].as_str(), Some("file" | "directory"))
            && entry["size"].is_number()
            && entry["modifiedAt"].is_number()
    };
    let fits = value.is_object()
        && bounded(&value["name"], 1_024)
        && bounded(&value["path"], PATH)
        && bounded(&value["root"], PATH)
        && (value["parentPath"].is_null() && value.get("parentPath").is_some() || bounded(&value["parentPath"], PATH))
        && value["entries"].as_array().is_some_and(|entries| entries.len() <= WORKSPACE_DIRECTORY_LIMIT && entries.iter().all(entry))
        && value["truncated"].is_boolean();
    if fits { Ok(value.clone()) } else { Err("Invalid workspace directory.".into()) }
}

/// `decodeVoid`.
fn decode_void(value: &Value) -> Result<Value, String> {
    if value.is_null() { Ok(Value::Null) } else { Err("The remote server returned data.".into()) }
}

fn service_error(error: ServiceError) -> Failure {
    error.into()
}

/// The attachment channels of one app.
pub struct AttachmentChannels {
    services: AppServices,
    pages: Arc<FilePreviewPages>,
}

impl AttachmentChannels {
    pub fn new(services: AppServices, pages: Arc<FilePreviewPages>) -> Self {
        Self { services, pages }
    }

    /// Answers one channel of [`METHODS`]; `None` for another name.
    pub async fn call(&self, method: &str, params: &Value) -> Option<Result<Value, Failure>> {
        if !METHODS.contains(&method) {
            return None;
        }
        Some(self.answer(method, params).await)
    }

    async fn answer(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let scoped = |parse: fn(&Value) -> Checked<Value>| inputs::agent_request(params, parse).map_err(Failure::plain);
        let agents = self.services.agents();
        match method {
            "agent:release-file-preview" => {
                let address = params.as_str().filter(|address| preview_pages::is_preview_page_url(address));
                self.pages.release(address.ok_or_else(|| Failure::plain("Invalid file preview page URL."))?);
                Ok(Value::Null)
            }
            "agent:add-preview-page" => {
                let html = params.as_str().filter(|html| utf16_len(html) <= CHAT_VISUAL_PAGE_LIMIT);
                let html = html.ok_or_else(|| Failure::plain("Invalid preview page."))?;
                Ok(json!(self.pages.add("text/html", html.as_bytes(), self.pages.generation(), None)))
            }
            "agent:import-attachments" | "agent:import-attachment-data" => {
                let parse = if method == "agent:import-attachments" { parse_import } else { parse_data };
                let (server, import) = inputs::agent_request(params, parse).map_err(Failure::plain)?;
                if server == LOCAL_SERVER_ID {
                    let data = import.data.iter().map(FileData::to_value).collect();
                    return Ok(json!(agents.prepare_imported_attachments(import.paths, data).await.map_err(service_error)?));
                }
                self.upload_imports(&server, import).await
            }
            "agent:choose-attachments" => {
                let (server, filter) = inputs::agent_request(params, parse_choose).map_err(Failure::plain)?;
                self.choose(&server, &filter).await
            }
            "agent:discard-draft-attachment" => {
                let (server, id) = scoped(|value| require_string(Some(value), "attachmentId", IDENTIFIER).map(Value::String))?;
                let id = id.as_str().unwrap_or_default();
                if server == LOCAL_SERVER_ID {
                    agents.discard_draft_attachment(id).await.map_err(service_error)?;
                    return Ok(Value::Null);
                }
                let route = format!("/v1/attachments/{}", encode_uri_component(id));
                let init = RemoteRequestInit { method: Some("DELETE".into()), body: None, timeout_ms: None };
                Ok(self.services.servers().request_decoded(&server, &route, init, decode_void).await?)
            }
            "agent:stop-attachment-download" => {
                let (server, id) = scoped(|value| require_string(Some(value), "attachmentId", IDENTIFIER).map(Value::String))?;
                if server != LOCAL_SERVER_ID {
                    self.services.servers().stop_attachment_download(id.as_str().unwrap_or_default(), &server).await;
                }
                Ok(Value::Null)
            }
            "agent:list-workspace-directory" => {
                let (server, parsed) = scoped(parse_workspace_file)?;
                let (agent, path) = (parsed["agentId"].as_str().unwrap_or_default(), parsed["path"].as_str().unwrap_or_default());
                if server == LOCAL_SERVER_ID {
                    return agents.list_local_workspace_directory(agent, path).await.map_err(service_error);
                }
                if !self.services.servers().supports_capability(&server, WORKSPACE_DIRECTORY_CAPABILITY).await {
                    return Err(Failure::plain(source_text("error.team.workspaceDirectoryUnsupported", &[])));
                }
                let body = json!({ "agentId": agent, "path": path });
                let init = RemoteRequestInit::post(body);
                Ok(self.services.servers().request_decoded(&server, WORKSPACE_DIRECTORY_ROUTE, init, decode_workspace_directory).await?)
            }
            "agent:preview-shared-file" => {
                let (server, parsed) = scoped(parse_preview_shared)?;
                let generation = self.pages.generation();
                let limit = parsed.get("maxBytes").and_then(Value::as_u64).map(|limit| limit as usize);
                let path = parsed["path"].as_str().unwrap_or_default();
                if server == LOCAL_SERVER_ID {
                    let file = agents.resolve_shared_file(path, false, true).await.map_err(service_error)?;
                    return self.local_preview(&file, generation, limit).await;
                }
                let (bytes, name) =
                    self.services.servers().download_shared_file(path, &server, limit.map(|limit| limit as u64)).await?;
                preview_from_bytes(&self.pages, &name, &bytes, generation)
            }
            "agent:preview-workspace-file" => {
                let (server, parsed) = scoped(parse_preview_workspace)?;
                let generation = self.pages.generation();
                let limit = parsed.get("maxBytes").and_then(Value::as_u64).map(|limit| limit as usize);
                let (agent, path) = (parsed["agentId"].as_str().unwrap_or_default(), parsed["path"].as_str().unwrap_or_default());
                let exact = parsed["exactPath"] == true;
                if server == LOCAL_SERVER_ID {
                    let file = agents.resolve_local_workspace_file(agent, path, exact).await.map_err(service_error)?;
                    return self.local_preview(&file, generation, limit).await;
                }
                let (bytes, name) = self
                    .services
                    .servers()
                    .download_workspace_file(agent, path, &server, limit.map(|limit| limit as u64), exact)
                    .await?;
                preview_from_bytes(&self.pages, &name, &bytes, generation)
            }
            _ => Err(Failure::plain(format!("Unknown attachment channel: {method}"))),
        }
    }

    /// The preview of a resolved local file (`{ path, name, size }`).
    async fn local_preview(&self, file: &Value, generation: u64, limit: Option<usize>) -> Result<Value, Failure> {
        let path = PathBuf::from(file["path"].as_str().unwrap_or_default());
        let name = file["name"].as_str().unwrap_or_default();
        let size = file["size"].as_f64().unwrap_or_default().max(0.0) as u64;
        local_preview(&self.pages, path, name, size, generation, limit).await
    }

    async fn supports(&self, server: &str, capability: &str) -> bool {
        server == LOCAL_SERVER_ID || self.services.servers().supports_capability(server, capability).await
    }

    /// `chooseAttachments`: the open dialog with the filter of what the server takes, then the chosen files.
    async fn choose(&self, server: &str, filter: &str) -> Result<Value, Failure> {
        let mut options = json!({ "properties": ["openFile", "multiSelections"] });
        if filter == "images" {
            options["filters"] = json!([{ "name": source_text("dialog.filter.images", &[]), "extensions": IMAGE }]);
        } else if !self.supports(server, ANY_FILE_CAPABILITY).await {
            let extensions = supported_extensions(
                self.supports(server, EML_CAPABILITY).await,
                self.supports(server, MEDIA_CAPABILITY).await,
                self.supports(server, ZIP_CAPABILITY).await,
                self.supports(server, MP4_CAPABILITY).await,
                self.supports(server, SVG_CAPABILITY).await,
            );
            options["filters"] = json!([{ "name": source_text("dialog.filter.supportedFiles", &[]), "extensions": extensions }]);
        }
        let chosen = self.services.shell().show_open_dialog(options).await.map_err(service_error)?;
        if chosen["canceled"] == true {
            return Ok(json!([]));
        }
        let paths: Vec<String> =
            chosen["filePaths"].as_array().into_iter().flatten().filter_map(|path| path.as_str().map(str::to_owned)).collect();
        if server == LOCAL_SERVER_ID {
            return Ok(json!(self.services.agents().prepare_attachments(paths).await.map_err(service_error)?));
        }
        if paths.len() > ATTACHMENTS {
            return Err(Failure::plain(too_many()));
        }
        self.assert_support(server, &paths.iter().map(|path| basename(path)).collect::<Vec<_>>()).await?;
        let files = read_files(paths).await?;
        self.upload(server, files, None).await
    }

    /// `uploadRemoteImports`.
    async fn upload_imports(&self, server: &str, import: Import) -> Result<Value, Failure> {
        if import.paths.len() + import.data.len() > ATTACHMENTS {
            return Err(Failure::plain(too_many()));
        }
        let names: Vec<String> =
            import.paths.iter().map(|path| basename(path)).chain(import.data.iter().map(|item| basename(&item.name))).collect();
        self.assert_support(server, &names).await?;
        let mut files = read_files(import.paths).await?;
        files.extend(import.data.into_iter().map(|item| FileData { name: basename(&item.name), ..item }));
        self.upload(server, files, import.request_id).await
    }

    /// `uploadRemoteFiles`: the size limits, then every file at once (the progress id only for a single file).
    async fn upload(&self, server: &str, files: Vec<FileData>, request_id: Option<String>) -> Result<Value, Failure> {
        if files.iter().any(|file| file.bytes.len() > FILE_BYTES) {
            return Err(Failure::plain(source_text("error.attachment.fileTooLarge", &[])));
        }
        if files.iter().map(|file| file.bytes.len()).sum::<usize>() > TOTAL_BYTES {
            return Err(Failure::plain(source_text("error.attachment.totalTooLarge", &[])));
        }
        let progress = if files.len() == 1 { request_id } else { None };
        let uploads: Vec<_> = files
            .into_iter()
            .map(|file| {
                let (servers, server, progress) = (self.services.servers(), server.to_owned(), progress.clone());
                tokio::spawn(async move {
                    servers.upload_attachment(&file.name, &file.mime_type, file.bytes, &server, progress.as_deref()).await
                })
            })
            .collect();
        let mut summaries = Vec::with_capacity(uploads.len());
        for upload in uploads {
            summaries.push(upload.await.map_err(|error| Failure::plain(error.to_string()))??);
        }
        Ok(Value::Array(summaries))
    }

    /// `assertRemoteAttachmentSupport(remoteServers, serverId, names)`.
    async fn assert_support(&self, server: &str, names: &[String]) -> Result<(), Failure> {
        if !self.supports(server, ANY_FILE_CAPABILITY).await
            && let Some(name) = names.iter().find(|name| !is_supported_attachment_name(name))
        {
            return Err(Failure::plain(format!(
                "{name} is not supported. Attach {SUPPORTED_DESCRIPTION}. For other audio or video formats, export as MP3, MOV, or MP4, or attach a text transcript."
            )));
        }
        let checks: [(&[&str], &str, &str); 4] = [
            (MEDIA, MEDIA_CAPABILITY, "error.attachment.mediaUnsupported"),
            (ARCHIVE, ZIP_CAPABILITY, "error.attachment.zipUnsupported"),
            (MP4, MP4_CAPABILITY, "error.attachment.mp4Unsupported"),
            (SVG, SVG_CAPABILITY, "error.attachment.svgUnsupported"),
        ];
        for (extensions, capability, text) in checks {
            if names.iter().any(|name| has_extension(name, extensions)) && !self.supports(server, capability).await {
                return Err(Failure::plain(source_text(text, &[])));
            }
        }
        if names.iter().any(|name| has_extension(name, &["eml"])) && !self.supports(server, EML_CAPABILITY).await {
            return Err(Failure::plain(source_text("error.attachment.emlUnsupported", &[])));
        }
        Ok(())
    }
}

/// The checks of a file to read: a regular file (a directory gives Node's `EISDIR` text, a FIFO, socket or device
/// `error.attachment.unavailable`) of at most `limit` bytes (else the text `too_large`).
fn check_regular(metadata: &std::fs::Metadata, limit: usize, too_large: &str) -> Result<(), Failure> {
    if metadata.is_dir() {
        return Err(Failure::plain("EISDIR: illegal operation on a directory, read"));
    }
    if !metadata.is_file() {
        return Err(Failure::plain(source_text("error.attachment.unavailable", &[])));
    }
    if metadata.len() > limit as u64 {
        return Err(Failure::plain(source_text(too_large, &[])));
    }
    Ok(())
}

/// Opens `path` without waiting (`O_NONBLOCK` on Unix, so a FIFO put in place of a checked file cannot block the
/// open), then checks the opened handle with [`check_regular`] before anything is read.
fn open_regular(path: &Path, limit: usize, too_large: &str) -> Result<std::fs::File, Failure> {
    let io = |error: std::io::Error| Failure::plain(error.to_string());
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io)?;
    check_regular(&file.metadata().map_err(io)?, limit, too_large)?;
    Ok(file)
}

/// Reads one file of at most `limit` bytes. The TypeScript handlers `readFile` the path and check the size after;
/// here the path is checked ([`check_regular`]), opened without waiting and checked again ([`open_regular`]), and
/// the read stops at `limit + 1` bytes, so a file that grows meanwhile cannot make a larger allocation.
pub(super) fn read_bounded(path: &Path, limit: usize, too_large: &str) -> Result<Vec<u8>, Failure> {
    use std::io::Read;
    let io = |error: std::io::Error| Failure::plain(error.to_string());
    check_regular(&std::fs::metadata(path).map_err(io)?, limit, too_large)?;
    let file = open_regular(path, limit, too_large)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() > limit {
        return Err(Failure::plain(source_text(too_large, &[])));
    }
    Ok(bytes)
}

/// Reads the chosen files (`{ name: basename(path), mimeType: mimeTypeForName(path), bytes }`), each with
/// [`read_bounded`] (the upload limit of one file).
async fn read_files(paths: Vec<String>) -> Result<Vec<FileData>, Failure> {
    tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| {
                let bytes = read_bounded(Path::new(path), FILE_BYTES, "error.attachment.fileTooLarge")?;
                Ok(FileData { name: basename(path), mime_type: attachment_mime_type_for_name(path).to_owned(), bytes })
            })
            .collect()
    })
    .await
    .map_err(|error| Failure::plain(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use codebot_app_services::{RemoteServers, ShellEffects};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Remote {
        capabilities: Vec<&'static str>,
        uploads: Mutex<Vec<(String, String, usize, Option<String>)>>,
        requests: Mutex<Vec<(String, Option<String>, Option<Value>)>>,
    }

    #[async_trait]
    impl RemoteServers for Remote {
        async fn supports_capability(&self, _server: &str, capability: &str) -> bool {
            self.capabilities.contains(&capability)
        }
        async fn request(&self, _server: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
            self.requests.lock().unwrap().push((path.to_owned(), init.method, init.body));
            Ok(Value::Null)
        }
        async fn upload_attachment(
            &self,
            name: &str,
            mime_type: &str,
            bytes: Vec<u8>,
            _server: &str,
            request_id: Option<&str>,
        ) -> Result<Value, ServiceError> {
            self.uploads.lock().unwrap().push((name.into(), mime_type.into(), bytes.len(), request_id.map(str::to_owned)));
            Ok(json!({ "id": name }))
        }
        async fn download_shared_file(
            &self,
            path: &str,
            _server: &str,
            _max: Option<u64>,
        ) -> Result<(Vec<u8>, String), ServiceError> {
            Ok((b"<p>hi</p>".to_vec(), path.to_owned()))
        }
    }

    struct Dialog(Value, Mutex<Vec<Value>>);

    #[async_trait]
    impl ShellEffects for Dialog {
        async fn show_open_dialog(&self, options: Value) -> Result<Value, ServiceError> {
            self.1.lock().unwrap().push(options);
            Ok(self.0.clone())
        }
    }

    fn setup(remote: Remote) -> (AttachmentChannels, Arc<Remote>) {
        let services = AppServices::default();
        let remote = Arc::new(remote);
        services.install_servers(remote.clone());
        (AttachmentChannels::new(services, Arc::new(FilePreviewPages::default())), remote)
    }

    async fn call(channels: &AttachmentChannels, method: &str, payload: Value) -> Result<Value, Failure> {
        channels.call(method, &json!({ "serverId": "s1", "payload": payload })).await.unwrap()
    }

    #[test]
    fn imports_are_checked_as_typescript_checks_them() {
        let data = json!([{ "name": "a.txt", "mimeType": "text/plain", "bytes": [104, 105] }]);
        let parsed = parse_data(&data).unwrap();
        assert_eq!(parsed.data[0].bytes, b"hi");
        assert_eq!(parse_data(&json!([{ "name": "a", "mimeType": "t", "bytes": [256] }])).unwrap_err(), "Invalid attachment data.");
        let many = json!({ "paths": vec!["/a"; 11], "data": [] });
        assert_eq!(parse_import(&many).unwrap_err(), "Choose at most 10 files.");
        assert_eq!(parse_import(&json!({ "paths": [""], "data": [] })).unwrap_err(), "Invalid attachment path.");
        assert_eq!(parse_choose(&json!({ "filter": "x" })).unwrap_err(), "Invalid attachment picker filter.");
        assert_eq!(max_bytes(Some(&json!(0))).unwrap_err(), "Invalid preview size limit.");
        let workspace = parse_preview_workspace(&json!({ "agentId": "a1", "path": "p", "exactPath": false })).unwrap();
        assert_eq!(workspace, json!({ "agentId": "a1", "path": "p", "action": "open" }));
    }

    #[test]
    fn previews_have_a_kind_and_html_gets_a_page() {
        assert_eq!(preview_kind("Notes.MD", "text/plain"), "markdown");
        assert_eq!(preview_kind("a.png", "image/png"), "image");
        assert_eq!(preview_kind("a.bin", "application/octet-stream"), "none");
        let pages = FilePreviewPages::default();
        let page = preview_from_bytes(&pages, "a.html", b"<p>", 0).unwrap();
        assert_eq!(page["previewKind"], "text");
        assert_eq!(page["bytes"], json!([60, 112, 62]));
        assert!(preview_pages::is_preview_page_url(page["pageUrl"].as_str().unwrap()));
        let none = preview_from_bytes(&pages, "a.bin", b"x", 0).unwrap();
        assert_eq!(none, json!({ "name": "a.bin", "size": 1, "mimeType": "application/octet-stream", "previewKind": "none", "bytes": null }));
    }

    #[tokio::test]
    async fn remote_imports_need_the_server_support_and_upload_every_file() {
        let (channels, remote) = setup(Remote::default());
        let svg = json!({ "paths": [], "data": [{ "name": "x.svg", "mimeType": "image/svg+xml", "bytes": [1] }] });
        let refused = call(&channels, "agent:import-attachments", svg).await.unwrap_err();
        assert_eq!(refused.message, source_text("error.attachment.svgUnsupported", &[]));
        let odd = json!([{ "name": "x.weird", "mimeType": "a/b", "bytes": [1] }]);
        assert!(call(&channels, "agent:import-attachment-data", odd).await.unwrap_err().message.starts_with("x.weird is not supported."));
        let one = json!({ "paths": [], "data": [{ "name": "dir/a.txt", "mimeType": "text/plain", "bytes": [1, 2] }], "requestId": "r1" });
        assert_eq!(call(&channels, "agent:import-attachments", one).await.unwrap(), json!([{ "id": "a.txt" }]));
        assert_eq!(remote.uploads.lock().unwrap()[0], ("a.txt".into(), "text/plain".into(), 2, Some("r1".into())));
    }

    #[test]
    fn only_regular_files_within_the_limit_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        std::fs::write(&file, b"hello").unwrap();
        assert_eq!(read_bounded(&file, 5, "error.attachment.fileTooLarge").unwrap(), b"hello");
        let big = read_bounded(&file, 4, "error.attachment.fileTooLarge").unwrap_err();
        assert_eq!(big.message, "A file exceeds the 100 MB limit.");
        let directory = read_bounded(folder.path(), 5, "error.attachment.fileTooLarge").unwrap_err();
        assert_eq!(directory.message, "EISDIR: illegal operation on a directory, read");
        #[cfg(unix)]
        {
            let device = read_bounded(Path::new("/dev/zero"), 5, "error.attachment.fileTooLarge").unwrap_err();
            assert_eq!(device.message, "This file is no longer available.");
            let fifo = folder.path().join("pipe");
            let made = std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|status| status.success());
            if made {
                let refused = read_bounded(&fifo, 5, "error.attachment.fileTooLarge").unwrap_err();
                assert_eq!(refused.message, "This file is no longer available.");
            }
        }
    }

    /// A checked file swapped for a FIFO before the open: the open does not wait for a writer, and the handle is
    /// refused.
    #[cfg(unix)]
    #[test]
    fn a_file_swapped_for_a_fifo_is_refused_without_blocking() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::fs::write(&path, b"hello").unwrap();
        check_regular(&std::fs::metadata(&path).unwrap(), 5, "error.attachment.fileTooLarge").unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let (sender, receiver) = std::sync::mpsc::channel();
        let opened = path.clone();
        std::thread::spawn(move || {
            let _ = sender.send(open_regular(&opened, 5, "error.attachment.fileTooLarge").map(|_| ()));
        });
        let refused = receiver.recv_timeout(std::time::Duration::from_secs(5)).expect("the open does not block");
        assert_eq!(refused.unwrap_err().message, "This file is no longer available.");
    }

    #[tokio::test]
    async fn remote_uploads_of_paths_refuse_what_is_not_a_regular_small_file() {
        // A server that takes any file: only the read itself refuses.
        let (channels, remote) = setup(Remote { capabilities: vec![ANY_FILE_CAPABILITY], ..Remote::default() });
        let folder = tempfile::tempdir().unwrap();
        let directory = json!({ "paths": [folder.path().to_string_lossy()], "data": [] });
        let refused = call(&channels, "agent:import-attachments", directory).await.unwrap_err();
        assert_eq!(refused.message, "EISDIR: illegal operation on a directory, read");
        #[cfg(unix)]
        {
            let device = json!({ "paths": ["/dev/zero"], "data": [] });
            let refused = call(&channels, "agent:import-attachments", device).await.unwrap_err();
            assert_eq!(refused.message, "This file is no longer available.");
        }
        assert!(remote.uploads.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_picker_filters_what_the_server_takes() {
        let (channels, _remote) = setup(Remote::default());
        let shell = Arc::new(Dialog(json!({ "canceled": true, "filePaths": [] }), Mutex::default()));
        channels.services.install_shell(shell.clone());
        assert_eq!(call(&channels, "agent:choose-attachments", json!({ "filter": "all" })).await.unwrap(), json!([]));
        let options = shell.1.lock().unwrap()[0].clone();
        let extensions = options["filters"][0]["extensions"].as_array().unwrap();
        assert!(!extensions.contains(&json!("svg")) && !extensions.contains(&json!("eml")) && extensions.contains(&json!("pdf")));
        assert_eq!(options["filters"][0]["name"], "Supported files");
    }

    #[tokio::test]
    async fn drafts_folders_and_previews_of_another_server() {
        let (channels, remote) = setup(Remote::default());
        call(&channels, "agent:discard-draft-attachment", json!("a 1")).await.unwrap();
        assert_eq!(remote.requests.lock().unwrap()[0], ("/v1/attachments/a%201".into(), Some("DELETE".into()), None));
        let refused = call(&channels, "agent:list-workspace-directory", json!({ "agentId": "a1", "path": "." })).await.unwrap_err();
        assert_eq!(refused.message, "Showing folders is not supported by this connection.");
        let preview = call(&channels, "agent:preview-shared-file", json!({ "path": "page.html" })).await.unwrap();
        assert_eq!(preview["mimeType"], "text/html");
        let page = preview["pageUrl"].as_str().unwrap().to_owned();
        assert!(channels.call("agent:release-file-preview", &json!("codebot-visual://preview/x")).await.unwrap().is_err());
        channels.call("agent:release-file-preview", &json!(page)).await.unwrap().unwrap();
        let added = channels.call("agent:add-preview-page", &json!("<p>")).await.unwrap().unwrap();
        assert!(preview_pages::is_preview_page_url(added.as_str().unwrap()));
    }
}
