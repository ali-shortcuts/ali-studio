//! Wave-18 media send (the last code gap in the telegram matrix):
//! photo/document/video/audio/animation/voice to the owner's own
//! chats, by `file_id`, by HTTPS URL, or by multipart upload.
//!
//! Same lawful, local-guard model as text send: chat must be named,
//! captions are capped at Telegram's 1024 characters and must never
//! contain a bot token, URLs must be HTTPS without embedded
//! credentials, uploads are size-capped per kind (Bot API limits:
//! 10 MB photos, 50 MB other files) with a sanitized filename and an
//! allow-listed content type. Every refusal happens locally and
//! sends nothing. There is no bulk/unsolicited path: one call, one
//! chat the bot belongs to, exactly like `send_message`.

use crate::bot_api::{ApiError, BotApi, Transport};
use crate::model::{host_is_nonpublic, redact_token_like, Message};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Document,
    Video,
    Audio,
    Animation,
    Voice,
}

impl MediaKind {
    /// Every supported kind (completeness checks iterate this).
    pub const ALL: [MediaKind; 6] = [
        MediaKind::Photo,
        MediaKind::Document,
        MediaKind::Video,
        MediaKind::Audio,
        MediaKind::Animation,
        MediaKind::Voice,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Photo => "photo",
            MediaKind::Document => "document",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
            MediaKind::Animation => "animation",
            MediaKind::Voice => "voice",
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            MediaKind::Photo => "sendPhoto",
            MediaKind::Document => "sendDocument",
            MediaKind::Video => "sendVideo",
            MediaKind::Audio => "sendAudio",
            MediaKind::Animation => "sendAnimation",
            MediaKind::Voice => "sendVoice",
        }
    }
    /// Bot API parameter / multipart field name.
    pub fn field(self) -> &'static str {
        match self {
            MediaKind::Photo => "photo",
            MediaKind::Document => "document",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
            MediaKind::Animation => "animation",
            MediaKind::Voice => "voice",
        }
    }
    /// Bot API upload ceiling for this kind.
    pub fn max_upload_bytes(self) -> usize {
        match self {
            MediaKind::Photo => 10 * 1024 * 1024,
            _ => 50 * 1024 * 1024,
        }
    }
    fn content_types(self) -> &'static [&'static str] {
        match self {
            MediaKind::Photo => &["image/jpeg", "image/png", "image/webp"],
            MediaKind::Document => &[
                "application/pdf",
                "application/zip",
                "text/plain",
                "text/csv",
                "application/octet-stream",
            ],
            MediaKind::Video => &["video/mp4", "video/quicktime", "video/webm"],
            MediaKind::Audio => &["audio/mpeg", "audio/ogg", "audio/wav", "audio/x-m4a"],
            MediaKind::Animation => &["image/gif", "video/mp4"],
            MediaKind::Voice => &["audio/ogg", "audio/mpeg"],
        }
    }
}

/// Where the media comes from. Uploads go through
/// [`BotApi::send_media_upload`] (bytes never pass through JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaSource {
    /// A `file_id` Telegram already knows (from an earlier message).
    FileId(String),
    /// A public HTTPS URL Telegram fetches itself.
    Url(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendMediaOptions {
    pub caption: Option<String>,
    pub disable_notification: bool,
    pub reply_to_message_id: Option<i64>,
    /// Photo/video/animation spoiler blur.
    pub has_spoiler: bool,
}

fn validate_caption(caption: Option<&str>) -> Result<(), ApiError> {
    if let Some(caption) = caption {
        if caption.chars().count() > 1024 {
            return Err(ApiError::InvalidRequest(
                "caption exceeds the Bot API 1024-character limit".into(),
            ));
        }
        if redact_token_like(caption) != caption {
            return Err(ApiError::InvalidRequest(
                "caption must not contain a bot token".into(),
            ));
        }
    }
    Ok(())
}

fn validate_source(source: &MediaSource) -> Result<String, ApiError> {
    match source {
        MediaSource::FileId(id) => {
            let id = id.trim();
            if id.len() < 10
                || id.len() > 512
                || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                || redact_token_like(id) != id
            {
                return Err(ApiError::InvalidRequest(
                    "file_id must be 10-512 letters/digits/dash/underscore".into(),
                ));
            }
            Ok(id.to_string())
        }
        MediaSource::Url(url) => {
            let url = url.trim();
            let rest = url.strip_prefix("https://").ok_or_else(|| {
                ApiError::InvalidRequest("media URL must be https://".into())
            })?;
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            // Telegram fetches this URL itself: only a plain public
            // host with a sane port, never credentials, backslash
            // authority tricks, percent-encoded hosts, or a
            // private/loopback address in any spelling.
            let mut authority_ok = true;
            let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
                match v6.split_once(']') {
                    Some((h, "")) => (h, None),
                    Some((h, p)) => match p.strip_prefix(':') {
                        Some(port) => (h, Some(port)),
                        None => { authority_ok = false; (h, None) }
                    },
                    None => { authority_ok = false; ("", None) }
                }
            } else {
                match authority.rsplit_once(':') {
                    Some((h, p)) => (h, Some(p)),
                    None => (authority, None),
                }
            };
            let port_ok = port
                .map(|p| {
                    !p.is_empty()
                        && p.chars().all(|c| c.is_ascii_digit())
                        && matches!(p.parse::<u32>(), Ok(1..=65535))
                })
                .unwrap_or(true);
            if !authority_ok
                || authority.is_empty()
                || authority.contains('@')
                || host_is_nonpublic(host)
                || !port_ok
                || url.len() > 2048
                || url.contains('\\')
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
                || redact_token_like(url) != url
            {
                return Err(ApiError::InvalidRequest(
                    "media URL must be a plain public https URL without credentials".into(),
                ));
            }
            Ok(url.to_string())
        }
    }
}

/// Sanitize an upload filename: basename only, no quotes/controls/
/// path separators, bounded. Returns the name actually sent.
pub fn sanitize_filename(raw: &str) -> Result<String, ApiError> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty()
        || base == "."
        || base == ".."
        || base.chars().count() > 128
        || base.chars().any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '?' | '*'))
        || redact_token_like(base) != base
    {
        return Err(ApiError::InvalidRequest(
            "upload filename is empty, too long, or contains unsafe characters".into(),
        ));
    }
    Ok(base.to_string())
}

impl<T: Transport> BotApi<T> {
    /// Send media by `file_id` or HTTPS URL to one of the owner's
    /// chats. All guards run locally; nothing is sent on refusal.
    pub fn send_media(
        &self,
        kind: MediaKind,
        chat_id: i64,
        source: &MediaSource,
        options: &SendMediaOptions,
    ) -> Result<Message, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        validate_caption(options.caption.as_deref())?;
        if options.reply_to_message_id.is_some_and(|id| id <= 0) {
            return Err(ApiError::InvalidRequest(
                "reply_to_message_id must be positive".into(),
            ));
        }
        let value = validate_source(source)?;
        let mut params = json!({ "chat_id": chat_id, kind.field(): value });
        apply_options_json(&mut params, kind, options);
        self.call_json(kind.method(), params)
    }

    pub fn send_photo(
        &self,
        chat_id: i64,
        source: &MediaSource,
        caption: Option<&str>,
    ) -> Result<Message, ApiError> {
        self.send_media(
            MediaKind::Photo,
            chat_id,
            source,
            &SendMediaOptions { caption: caption.map(str::to_string), ..Default::default() },
        )
    }

    pub fn send_document(
        &self,
        chat_id: i64,
        source: &MediaSource,
        caption: Option<&str>,
    ) -> Result<Message, ApiError> {
        self.send_media(
            MediaKind::Document,
            chat_id,
            source,
            &SendMediaOptions { caption: caption.map(str::to_string), ..Default::default() },
        )
    }

    /// Upload media bytes via multipart/form-data. Size, filename and
    /// content type are validated locally; the bytes and caption are
    /// never logged or recorded by the mock transport.
    #[allow(clippy::too_many_arguments)]
    pub fn send_media_upload(
        &self,
        kind: MediaKind,
        chat_id: i64,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
        options: &SendMediaOptions,
    ) -> Result<Message, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        validate_caption(options.caption.as_deref())?;
        if bytes.is_empty() {
            return Err(ApiError::InvalidRequest("upload is empty".into()));
        }
        if bytes.len() > kind.max_upload_bytes() {
            return Err(ApiError::InvalidRequest(format!(
                "upload exceeds the Bot API {} MB limit for {}",
                kind.max_upload_bytes() / (1024 * 1024),
                kind.field()
            )));
        }
        let content_type = content_type.trim().to_ascii_lowercase();
        if !kind.content_types().contains(&content_type.as_str()) {
            return Err(ApiError::InvalidRequest(format!(
                "content type is not allowed for {} (allowed: {})",
                kind.field(),
                kind.content_types().join(", ")
            )));
        }
        let filename = sanitize_filename(filename)?;
        let mut fields: Vec<(String, String)> = vec![("chat_id".into(), chat_id.to_string())];
        if let Some(caption) = &options.caption {
            fields.push(("caption".into(), caption.clone()));
        }
        if options.disable_notification {
            fields.push(("disable_notification".into(), "true".into()));
        }
        if let Some(reply) = options.reply_to_message_id {
            if reply <= 0 {
                return Err(ApiError::InvalidRequest(
                    "reply_to_message_id must be positive".into(),
                ));
            }
            fields.push(("reply_to_message_id".into(), reply.to_string()));
        }
        if options.has_spoiler && matches!(kind, MediaKind::Photo | MediaKind::Video | MediaKind::Animation) {
            fields.push(("has_spoiler".into(), "true".into()));
        }
        self.call_upload(kind.method(), &fields, kind.field(), &filename, &content_type, bytes)
    }
}

/// One item of a media album (`sendMediaGroup`, wave 20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaGroupItem {
    pub kind: MediaKind,
    pub source: MediaSource,
    pub caption: Option<String>,
    pub has_spoiler: bool,
}

/// Sanitized `getFile` result (wave 20). Telegram's `file_path` is
/// deliberately *not* carried: the download URL built from it embeds
/// the bot token, so no log/dashboard/monitor surface may hold it.
/// Only identity, size and path presence are exposed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileInfo {
    pub file_id: String,
    pub file_unique_id: String,
    pub file_size: Option<i64>,
    pub has_file_path: bool,
}

impl<T: Transport> BotApi<T> {
    /// Send an album of 2-10 items to one of the owner's chats
    /// (Bot API `sendMediaGroup`). Mixing rules enforced locally:
    /// documents only with documents, audio only with audio,
    /// photo/video may mix; animation/voice cannot be grouped.
    /// Every item's source/caption is validated before sending;
    /// a refusal sends nothing. Returns one message per item and
    /// fails closed if Telegram returns a different count.
    pub fn send_media_group(
        &self,
        chat_id: i64,
        items: &[MediaGroupItem],
        disable_notification: bool,
        reply_to_message_id: Option<i64>,
    ) -> Result<Vec<Message>, ApiError> {
        if chat_id == 0 {
            return Err(ApiError::InvalidRequest("chat_id must not be 0".into()));
        }
        if !(2..=10).contains(&items.len()) {
            return Err(ApiError::InvalidRequest(
                "media group must contain 2-10 items".into(),
            ));
        }
        if reply_to_message_id.is_some_and(|id| id <= 0) {
            return Err(ApiError::InvalidRequest(
                "reply_to_message_id must be positive".into(),
            ));
        }
        let family = |kind: MediaKind| match kind {
            MediaKind::Photo | MediaKind::Video => "photo/video",
            MediaKind::Document => "document",
            MediaKind::Audio => "audio",
            MediaKind::Animation | MediaKind::Voice => "ungroupable",
        };
        let first_family = family(items[0].kind);
        if first_family == "ungroupable"
            || items.iter().any(|item| family(item.kind) != first_family)
        {
            return Err(ApiError::InvalidRequest(
                "media group items must be all photo/video, all document, or all audio"
                    .into(),
            ));
        }
        let mut media = Vec::with_capacity(items.len());
        for item in items {
            validate_caption(item.caption.as_deref())?;
            let value = validate_source(&item.source)?;
            let mut entry = json!({ "type": item.kind.label(), "media": value });
            if let Some(caption) = &item.caption {
                entry["caption"] = json!(caption);
            }
            if item.has_spoiler
                && matches!(item.kind, MediaKind::Photo | MediaKind::Video)
            {
                entry["has_spoiler"] = json!(true);
            }
            media.push(entry);
        }
        let mut params = json!({ "chat_id": chat_id, "media": media });
        if disable_notification {
            params["disable_notification"] = json!(true);
        }
        if let Some(reply) = reply_to_message_id {
            params["reply_parameters"] = json!({ "message_id": reply });
        }
        let messages: Vec<Message> = self.call_json("sendMediaGroup", params)?;
        if messages.len() != items.len() {
            return Err(ApiError::Malformed(format!(
                "sendMediaGroup: expected {} messages, got {}",
                items.len(),
                messages.len()
            )));
        }
        Ok(messages)
    }

    /// `getFile` metadata for a `file_id` the bot already knows,
    /// sanitized (see [`FileInfo`]): the token-bearing download
    /// path never leaves this call.
    pub fn get_file(&self, file_id: &str) -> Result<FileInfo, ApiError> {
        let file_id = validate_source(&MediaSource::FileId(file_id.to_string()))?;
        let result: Value = self.call_json("getFile", json!({ "file_id": file_id }))?;
        // Server-supplied ids are untrusted: only carry values that
        // pass the same shape checks as a caller-supplied file_id,
        // and never a negative size.
        let clean_id = |v: Option<&str>, min_len: usize| -> Option<String> {
            v.filter(|id| {
                (min_len..=512).contains(&id.len())
                    && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    && redact_token_like(id) == *id
            })
            .map(str::to_string)
        };
        Ok(FileInfo {
            file_id: clean_id(result.get("file_id").and_then(Value::as_str), 10)
                .unwrap_or_else(|| file_id.clone()),
            file_unique_id: clean_id(result.get("file_unique_id").and_then(Value::as_str), 1)
                .unwrap_or_default(),
            file_size: result
                .get("file_size")
                .and_then(Value::as_i64)
                .filter(|n| *n >= 0),
            has_file_path: result
                .get("file_path")
                .and_then(Value::as_str)
                .map(|p| !p.is_empty())
                .unwrap_or(false),
        })
    }
}

fn apply_options_json(params: &mut Value, kind: MediaKind, options: &SendMediaOptions) {
    if let Some(caption) = &options.caption {
        params["caption"] = json!(caption);
    }
    if options.disable_notification {
        params["disable_notification"] = json!(true);
    }
    if let Some(reply) = options.reply_to_message_id {
        params["reply_parameters"] = json!({ "message_id": reply });
    }
    if options.has_spoiler
        && matches!(kind, MediaKind::Photo | MediaKind::Video | MediaKind::Animation)
    {
        params["has_spoiler"] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot_api::MockTransport;
    use crate::model::BotToken;

    fn api() -> BotApi<MockTransport> {
        BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            MockTransport::new(),
        )
    }

    fn message_json(id: i64) -> Value {
        json!({
            "message_id": id, "date": 1_700_000_000,
            "chat": {"id": -1001, "type": "supergroup", "title": "Own group"},
            "photo": [{"file_id": "AgACAgIAAxkBAAI", "width": 90, "height": 90}]
        })
    }

    #[test]
    fn media_by_file_id_and_url_mock() {
        let api = api();
        api.transport().expect_ok("sendPhoto", message_json(11));
        let sent = api
            .send_photo(-1001, &MediaSource::FileId("AgACAgIAAxkBAAIxyz_123".into()), Some("hello"))
            .unwrap();
        assert_eq!(sent.message_id, 11);
        api.transport().expect_ok("sendDocument", message_json(12));
        api.send_document(
            -1001,
            &MediaSource::Url("https://example.com/report.pdf".into()),
            None,
        )
        .unwrap();
        let calls = api.transport().calls.lock().unwrap();
        assert_eq!(calls[0].0, "sendPhoto");
        assert_eq!(calls[0].1["photo"], "AgACAgIAAxkBAAIxyz_123");
        assert_eq!(calls[0].1["caption"], "hello");
        assert_eq!(calls[1].1["document"], "https://example.com/report.pdf");
    }

    #[test]
    fn media_upload_mock_records_shape_only() {
        let api = api();
        api.transport().expect_ok("sendPhoto", message_json(13));
        let bytes = b"\xff\xd8\xff\xe0fake-jpeg-bytes";
        api.send_media_upload(
            MediaKind::Photo,
            -1001,
            "../../etc/photo.jpg",
            "image/jpeg",
            bytes,
            &SendMediaOptions { caption: Some("caption marker".into()), ..Default::default() },
        )
        .unwrap();
        let calls = api.transport().multipart_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "sendPhoto");
        assert_eq!(calls[0].filename, "photo.jpg", "path traversal stripped");
        assert_eq!(calls[0].byte_len, bytes.len());
        assert!(calls[0].field_names.contains(&"caption".to_string()));
        let recorded = format!("{:?}", calls[0]);
        assert!(!recorded.contains("caption marker"), "caption never recorded");
        assert!(!recorded.contains("fake-jpeg"), "bytes never recorded");
    }

    #[test]
    fn media_guards_refuse_locally_and_send_nothing() {
        let api = api();
        let opts = SendMediaOptions::default();
        // http URL, credential URL, token caption, overlong caption,
        // bad file_id, zero chat: all refused, zero transport calls.
        assert!(api.send_media(MediaKind::Photo, -1, &MediaSource::Url("http://x.example/a.jpg".into()), &opts).is_err());
        assert!(api.send_media(MediaKind::Photo, -1, &MediaSource::Url("https://user:pass@x.example/a.jpg".into()), &opts).is_err());
        let token_caption = SendMediaOptions {
            caption: Some("leak 123456789:AAEexampleTokenValue_1234567890abc".into()),
            ..Default::default()
        };
        assert!(api.send_media(MediaKind::Photo, -1, &MediaSource::FileId("AgACAgIAAxkBAAIxyz".into()), &token_caption).is_err());
        let long_caption = SendMediaOptions { caption: Some("x".repeat(1025)), ..Default::default() };
        assert!(api.send_media(MediaKind::Photo, -1, &MediaSource::FileId("AgACAgIAAxkBAAIxyz".into()), &long_caption).is_err());
        assert!(api.send_media(MediaKind::Photo, -1, &MediaSource::FileId("bad id!".into()), &opts).is_err());
        assert!(api.send_media(MediaKind::Photo, 0, &MediaSource::FileId("AgACAgIAAxkBAAIxyz".into()), &opts).is_err());
        // Upload guards: empty, wrong type for kind, unsafe filename.
        assert!(api.send_media_upload(MediaKind::Photo, -1, "a.jpg", "image/jpeg", b"", &opts).is_err());
        assert!(api.send_media_upload(MediaKind::Photo, -1, "a.exe", "application/x-msdownload", b"MZ", &opts).is_err());
        assert!(api.send_media_upload(MediaKind::Document, -1, "a\"b.pdf", "application/pdf", b"%PDF", &opts).is_err());
        // Private/loopback hosts, bad ports and backslash authorities
        // are refused locally too.
        for bad in ["https://127.0.0.1/a.jpg", "https://10.0.0.5/a.jpg",
                    "https://[::1]/a.jpg", "https://localhost/a.jpg",
                    "https://example.com:99999/a.jpg",
                    "https://example.com\\@evil.example/a.jpg"] {
            assert!(api.send_media(MediaKind::Photo, -1,
                &MediaSource::Url(bad.into()), &opts).is_err(), "{bad}");
        }
        assert_eq!(api.transport().call_count(), 0);
        assert_eq!(api.transport().multipart_calls.lock().unwrap().len(), 0);
        assert_eq!(sanitize_filename("C:\\Users\\ali\\report.pdf").unwrap(), "report.pdf");
    }

    #[test]
    fn media_upload_over_loopback_http() {
        // Real HttpTransport multipart against a loopback mock Bot API
        // server: proves boundary/fields/file part on the wire.
        use crate::bot_api::HttpTransport;
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 { break; }
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).into_owned();
                if text.contains("--\r\n") || text.trim_end().ends_with("--") {
                    break;
                }
                if raw.len() > 65_536 { break; }
            }
            let body = serde_json::json!({"ok": true, "result": message_json(21)}).to_string();
            let _ = stream.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
            );
            String::from_utf8_lossy(&raw).into_owned()
        });
        let transport = HttpTransport::with_base(format!("http://127.0.0.1:{port}")).unwrap();
        let api = BotApi::new(
            BotToken::new("123456789:AAEexampleTokenValue_1234567890abc").unwrap(),
            transport,
        );
        let sent = api
            .send_media_upload(
                MediaKind::Document,
                -1001,
                "report.pdf",
                "application/pdf",
                b"%PDF-1.4 fixture",
                &SendMediaOptions::default(),
            )
            .unwrap();
        assert_eq!(sent.message_id, 21);
        let request = server.join().unwrap();
        assert!(request.contains("multipart/form-data; boundary="), "{request}");
        assert!(request.contains("name=\"document\"; filename=\"report.pdf\""));
        assert!(request.contains("name=\"chat_id\""));
        assert!(request.contains("%PDF-1.4 fixture"));
    }
}
