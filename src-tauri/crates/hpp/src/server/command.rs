//! 浏览器命令边界：远程来源限制及进程级能力快照协调。
use axum::{
    extract::{rejection::JsonRejection, State as AxumState},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use hghub_hpp::{
    capabilities::MediaCapabilities, ipc, network_policy, PluginError, PluginManager, Result,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::RwLock;

pub(super) struct State {
    manager: Arc<PluginManager>,
    media: RwLock<MediaCapabilities>,
}

#[derive(Deserialize)]
pub(super) struct Command {
    command: String,
    args: Value,
    media: Option<MediaCapabilities>,
}

#[derive(Deserialize)]
struct HppArgs {
    action: String,
    params: Value,
}

#[derive(Deserialize)]
struct SecurityArgs {
    strict: bool,
}

impl State {
    pub fn new(manager: Arc<PluginManager>) -> Self {
        Self {
            manager,
            media: RwLock::new(MediaCapabilities::default()),
        }
    }

    async fn execute(&self, request: Command) -> Result<Value> {
        match request.command.as_str() {
            "app_boot" => Ok(json!({"strict_security": network_policy::strict_security()})),
            "security_set" => {
                let args: SecurityArgs = serde_json::from_value(request.args)
                    .map_err(|_| PluginError::invalid("strict 必须为布尔值"))?;
                network_policy::set_strict_security(args.strict).map_err(PluginError::internal)?;
                Ok(json!(network_policy::strict_security()))
            }
            "hpp_manage" => {
                let args: HppArgs = serde_json::from_value(request.args)
                    .map_err(|_| PluginError::invalid("hpp_manage 必须包含 action 与 params"))?;
                self.dispatch(args, request.media).await
            }
            _ => Err(PluginError::new("UNSUPPORTED", "服务器不支持此命令")),
        }
    }

    async fn dispatch(&self, args: HppArgs, media: Option<MediaCapabilities>) -> Result<Value> {
        // 清理与取消不创建会话，必须能绕过冲突页面和能力写锁释放资源。
        if matches!(
            args.action.as_str(),
            "cancel" | "media.release" | "media.preload.cancel"
        ) {
            return ipc::dispatch(&self.manager, args.action, args.params).await;
        }
        let media = validate_media(media)?;
        if args.action == "host.media.configure" {
            let explicit: MediaCapabilities = serde_json::from_value(args.params.clone())
                .map_err(|_| PluginError::invalid("播放能力格式无效"))?;
            if explicit != media {
                return Err(PluginError::invalid("播放能力参数与本页探测结果不一致"));
            }
        }
        validate_paths(&args.action, &args.params)?;
        let current = self.media.try_read().map_err(|_| capability_busy())?;
        if *current == media {
            if args.action == "host.media.configure" {
                return Ok(json!({"changed": false}));
            }
            return ipc::dispatch(&self.manager, args.action, args.params).await;
        }
        drop(current);
        // 不排队等写锁，避免能力切换竞争阻塞本页取消和后续重试。
        let mut current = self.media.try_write().map_err(|_| capability_busy())?;
        let configured = if *current != media {
            if self.manager.sessions.has_sessions() {
                return Err(PluginError::new(
                    "UNSUPPORTED",
                    "仍有媒体会话，无法切换播放能力；请先关闭其他页面的播放与图片会话后重试",
                ));
            }
            let value =
                ipc::dispatch(&self.manager, "host.media.configure".into(), json!(&media)).await?;
            *current = media;
            value
        } else {
            json!({"changed": false})
        };
        if args.action == "host.media.configure" {
            Ok(configured)
        } else {
            ipc::dispatch(&self.manager, args.action, args.params).await
        }
    }
}

fn capability_busy() -> PluginError {
    PluginError::new("RATE_LIMITED", "播放能力正在切换或仍有命令执行，请稍后重试")
}

fn validate_media(media: Option<MediaCapabilities>) -> Result<MediaCapabilities> {
    let media = media.ok_or_else(|| PluginError::invalid("插件命令必须携带本页 media 播放能力"))?;
    media.validate()?;
    Ok(media)
}

fn remote_url(location: &str) -> Result<()> {
    let url = url::Url::parse(location)
        .map_err(|_| PluginError::invalid("服务器来源仅允许 HTTP(S) URL，不接受本地路径"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || location.chars().any(char::is_control)
    {
        return Err(PluginError::invalid(
            "服务器来源仅允许不带认证信息的 HTTP(S) URL",
        ));
    }
    Ok(())
}

fn validate_paths(action: &str, params: &Value) -> Result<()> {
    match action {
        "distribution.preview" => {
            let locations = params["locations"]
                .as_array()
                .ok_or_else(|| PluginError::invalid("缺少 locations 数组"))?;
            for location in locations {
                remote_url(
                    location
                        .as_str()
                        .ok_or_else(|| PluginError::invalid("locations 必须为 URL 字符串数组"))?,
                )?;
            }
        }
        "import" => {
            if let Some(source) = params.get("source").filter(|v| !v.is_null()) {
                remote_url(
                    source
                        .as_str()
                        .ok_or_else(|| PluginError::invalid("source 必须为 HTTP(S) URL 或 null"))?,
                )?;
            }
        }
        "subscriptions.save" => {
            remote_url(
                params["location"]
                    .as_str()
                    .ok_or_else(|| PluginError::invalid("缺少 location"))?,
            )?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn failure(status: StatusCode, error: PluginError) -> Response {
    (status, Json(json!({"ok": false, "error": error}))).into_response()
}

pub(super) async fn handle(
    AxumState(state): AxumState<Arc<State>>,
    request: std::result::Result<Json<Command>, JsonRejection>,
) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(error) => {
            return failure(
                error.status(),
                PluginError::invalid("命令请求必须是有效且符合格式的 JSON"),
            )
        }
    };
    match state.execute(request).await {
        Ok(value) => Json(json!({"ok": true, "value": value})).into_response(),
        Err(error) => {
            let status = match error.code.as_str() {
                "INVALID_ARGUMENT" => StatusCode::BAD_REQUEST,
                "UNSUPPORTED" => StatusCode::UNPROCESSABLE_ENTITY,
                "RATE_LIMITED" => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::OK,
            };
            failure(status, error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hghub_hpp::{
        capabilities::{Codec, MediaFormat},
        media::MediaSessions,
    };

    fn args(action: &str, params: Value) -> HppArgs {
        HppArgs {
            action: action.into(),
            params,
        }
    }

    #[test]
    fn source_validation_covers_direct_import_and_distribution() {
        for location in [
            "/etc/private.js",
            "C:\\private.js",
            "file:///private.js",
            "content://private",
            "https://user:secret@example.com/plugin.js",
            "https://example.com/\n",
        ] {
            assert!(remote_url(location).is_err(), "{location}");
            assert!(
                validate_paths("distribution.preview", &json!({"locations":[location]})).is_err()
            );
            assert!(validate_paths("import", &json!({"source":location})).is_err());
            assert!(validate_paths("subscriptions.save", &json!({"location":location})).is_err());
        }
        assert!(validate_paths("import", &json!({"code":"source"})).is_ok());
        assert!(validate_paths("import", &json!({"source":null})).is_ok());
        assert!(validate_paths("import", &json!({"source":123})).is_err());
        for location in [
            "http://example.com/plugin.js",
            "https://example.com/list.json",
        ] {
            assert!(remote_url(location).is_ok());
        }
    }

    #[tokio::test]
    async fn capability_conflicts_preserve_sessions_and_cleanup_bypasses_writer() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(PluginManager::open(root.path().into()).unwrap());
        let _router = MediaSessions::http_router(&manager).unwrap();
        let state = State::new(manager.clone());
        manager
            .import_code(
                include_str!("../../tests/fixtures/synthetic.js").into(),
                None,
                false,
            )
            .await
            .unwrap();
        let assets = manager
            .prepare_assets(
                "fixture.source",
                vec![json!("https://media.example/cover.jpg")],
            )
            .await
            .unwrap();
        let empty = MediaCapabilities::default();
        let other = MediaCapabilities {
            codecs: vec![Codec::H264],
            formats: vec![MediaFormat::Progressive],
        };
        let error = state
            .dispatch(args("list", json!({})), Some(other.clone()))
            .await
            .unwrap_err();
        assert_eq!(error.code, "UNSUPPORTED");
        assert!(manager.sessions.has_sessions());
        assert_eq!(*state.media.read().await, empty);
        assert_eq!(
            state
                .dispatch(
                    args("host.media.configure", json!(&empty)),
                    Some(empty.clone())
                )
                .await
                .unwrap(),
            json!({"changed": false})
        );
        let writer = state.media.write().await;
        assert_eq!(
            state
                .dispatch(args("list", json!({})), Some(empty.clone()))
                .await
                .unwrap_err()
                .code,
            "RATE_LIMITED"
        );
        for action in ["cancel", "media.preload.cancel", "media.release"] {
            state
                .dispatch(
                    args(
                        action,
                        json!({"sessionId":assets["sessionId"],"requestId":"not-running"}),
                    ),
                    None,
                )
                .await
                .unwrap();
        }
        assert!(!manager.sessions.has_sessions());
        drop(writer);
        let reader = state.media.read().await;
        assert_eq!(
            state
                .dispatch(args("list", json!({})), Some(other.clone()))
                .await
                .unwrap_err()
                .code,
            "RATE_LIMITED"
        );
        state
            .dispatch(args("list", json!({})), Some(empty.clone()))
            .await
            .unwrap();
        drop(reader);
        state
            .dispatch(args("list", json!({})), Some(other.clone()))
            .await
            .unwrap();
        assert_eq!(*state.media.read().await, other);
        assert_eq!(
            state
                .dispatch(
                    args("host.media.configure", json!({"codecs":[],"formats":[]})),
                    Some(other),
                )
                .await
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
        manager
            .prepare_assets(
                "fixture.source",
                vec![json!("https://media.example/new.jpg")],
            )
            .await
            .unwrap();
        // 已打开的旧页也必须在每个后续请求重新核对，而非永久信任首次登记。
        assert_eq!(
            state
                .dispatch(args("list", json!({})), Some(empty))
                .await
                .unwrap_err()
                .code,
            "UNSUPPORTED"
        );
    }
}
