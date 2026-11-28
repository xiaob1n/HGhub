//! 用真实路由验证保护范围，不启动外部上游或读取正式数据。
use super::{access::Access, config::Config, router};
use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
    response::Response,
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use hghub_hpp::PluginManager;
use serde_json::{json, Value};
use std::{sync::Arc, task::Poll};
use tower::ServiceExt;

const PASSWORD: &str = "test-password-0123456789";
const ORIGIN: &str = "http://127.0.0.1:8080";

fn fixture() -> (tempfile::TempDir, Router) {
    let root = tempfile::tempdir().unwrap();
    let static_dir = root.path().join("dist");
    std::fs::create_dir_all(static_dir.join("assets")).unwrap();
    std::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><title>HGhub</title>",
    )
    .unwrap();
    std::fs::write(static_dir.join("assets/app.js"), "console.log('HGhub');").unwrap();
    let config = Config {
        bind: "127.0.0.1:0".into(),
        data_dir: root.path().join("data"),
        static_dir,
        access: Arc::new(Access::new("测试用户", PASSWORD, ORIGIN).unwrap()),
    };
    let manager = Arc::new(
        PluginManager::open(config.data_dir.join("hpp"))
            .unwrap()
            .remote_imports_only(),
    );
    let app = router(&config, manager).unwrap();
    (root, app)
}

fn authenticated(method: Method, path: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:8080")
        .header(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode(format!("测试用户:{PASSWORD}"))),
        )
}

fn post(body: Value) -> Request<Body> {
    authenticated(Method::POST, "/api/command")
        .header(header::ORIGIN, ORIGIN)
        .header("x-hghub-client", "web")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn value(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

fn secured(response: &Response, media: bool) {
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    assert_eq!(
        response.headers()["cross-origin-resource-policy"],
        "same-origin"
    );
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(!response
        .headers()
        .contains_key("access-control-allow-origin"));
    let csp = response.headers()["content-security-policy"]
        .to_str()
        .unwrap();
    if media {
        assert_eq!(csp, "sandbox; default-src 'none'");
    } else {
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
    }
}

#[tokio::test]
async fn all_routes_methods_and_fallbacks_require_basic_auth() {
    let (_root, app) = fixture();
    for path in ["/", "/assets/app.js", "/missing", "/hpp/missing/0", "/hpp"] {
        for method in [Method::GET, Method::HEAD, Method::OPTIONS, Method::POST] {
            let head = method == Method::HEAD;
            let request = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(
                response.headers()[header::WWW_AUTHENTICATE],
                "Basic realm=\"HGhub\", charset=\"UTF-8\""
            );
            secured(&response, path.starts_with("/hpp"));
            if head {
                assert!(to_bytes(response.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty());
            }
        }
    }
    for authorization in ["Basic invalid", "Bearer secret", "Basic dXNlcjp3cm9uZw=="] {
        let request = Request::builder()
            .uri("/")
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::AUTHORIZATION, authorization)
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = value(response).await;
        assert_eq!(body["ok"], false);
        assert!(!body.to_string().contains(authorization));
        assert!(!body.to_string().contains(PASSWORD));
    }
}

#[tokio::test]
async fn authenticated_static_head_and_media_errors_keep_security_headers() {
    let (_root, app) = fixture();
    for (path, status) in [
        ("/", StatusCode::OK),
        ("/assets/app.js", StatusCode::OK),
        ("/missing", StatusCode::NOT_FOUND),
        ("/hpp/missing/0", StatusCode::NOT_FOUND),
        ("/hpp/missing/not-an-index", StatusCode::BAD_REQUEST),
    ] {
        for method in [Method::GET, Method::HEAD] {
            let response = app
                .clone()
                .oneshot(
                    authenticated(method.clone(), path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{method} {path}");
            secured(&response, path.starts_with("/hpp"));
            let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            if method == Method::HEAD {
                assert!(body.is_empty(), "{path}");
            }
        }
    }
}

#[tokio::test]
async fn rejected_headers_never_poll_the_request_body() {
    let (_root, app) = fixture();
    for case in [
        "auth",
        "host",
        "origin",
        "missing-origin",
        "client",
        "fetch",
        "content-type",
    ] {
        let mut request = post(json!({"command":"app_boot","args":{}}));
        match case {
            "auth" => {
                request.headers_mut().remove(header::AUTHORIZATION);
            }
            "host" => {
                request
                    .headers_mut()
                    .insert(header::HOST, "evil.example".parse().unwrap());
            }
            "origin" => {
                request
                    .headers_mut()
                    .insert(header::ORIGIN, "http://evil.example".parse().unwrap());
            }
            "missing-origin" => {
                request.headers_mut().remove(header::ORIGIN);
            }
            "client" => {
                request.headers_mut().remove("x-hghub-client");
            }
            "fetch" => {
                request
                    .headers_mut()
                    .insert("sec-fetch-site", "cross-site".parse().unwrap());
            }
            "content-type" => {
                request
                    .headers_mut()
                    .insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
            }
            _ => unreachable!(),
        }
        *request.body_mut() = Body::from_stream(futures_util::stream::poll_fn(
            |_| -> Poll<Option<Result<Vec<u8>, std::io::Error>>> {
                panic!("头部校验失败后不得读取正文")
            },
        ));
        let response = app.clone().oneshot(request).await.unwrap();
        let status = match case {
            "auth" => StatusCode::UNAUTHORIZED,
            "host" => StatusCode::BAD_REQUEST,
            "content-type" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            _ => StatusCode::FORBIDDEN,
        };
        assert_eq!(response.status(), status, "{case}");
        secured(&response, false);
    }
    for path in ["/", "/hpp/missing/0"] {
        let request = authenticated(Method::GET, path)
            .header(header::ORIGIN, "null")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(request).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn command_envelopes_reject_invalid_inputs_without_fake_success() {
    let (_root, app) = fixture();
    let response = app
        .clone()
        .oneshot(post(json!({"command":"app_boot","args":{}})))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let boot = value(response).await;
    assert_eq!(boot["ok"], true);
    assert!(boot["value"]["strict_security"].is_boolean());
    let cases = [
        (
            json!({"command":"open_url","args":{}}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"command":"security_set","args":{"strict":"false"}}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"command":"hpp_manage","args":{"action":"list","params":{}}}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"command":"hpp_manage","args":{"action":"list","params":{}},"media":{"codecs":["h264"],"formats":[]}}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"command":"hpp_manage","args":{"action":"distribution.preview","params":{"locations":["C:\\private.js"],"requestId":"preview"}},"media":{"codecs":[],"formats":[]}}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"command":"hpp_manage","args":{"action":"import","params":{"code":"ignored","source":"file:///private.js"}},"media":{"codecs":[],"formats":[]}}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"command":"hpp_manage","args":{"action":"subscriptions.save","params":{"location":"/private.json"}},"media":{"codecs":[],"formats":[]}}),
            StatusCode::BAD_REQUEST,
        ),
    ];
    for (request, status) in cases {
        let response = app.clone().oneshot(post(request)).await.unwrap();
        assert_eq!(response.status(), status);
        secured(&response, false);
        let body = value(response).await;
        assert_eq!(body["ok"], false);
        assert!(body["error"]["code"].is_string());
    }
    for site in [None, Some("same-origin"), Some("none")] {
        let mut request = post(
            json!({"command":"hpp_manage","args":{"action":"list","params":{}},"media":{"codecs":[],"formats":[]}}),
        );
        if let Some(site) = site {
            request
                .headers_mut()
                .insert("sec-fetch-site", site.parse().unwrap());
        }
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(value(response).await, json!({"ok":true,"value":[]}));
    }
    let mut request = post(json!({}));
    *request.body_mut() = Body::from("{invalid");
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(value(response).await["error"]["code"], "INVALID_ARGUMENT");
}
