use axum::{body::Body, http::Response, routing::get, Router};
use hghub_hpp::{media::MediaSessions, PluginManager};
use serde_json::json;
use std::sync::Arc;

/// 服务器复用既有媒体核心；原生 loopback 仍由 transport 专项覆盖。
#[tokio::test]
async fn same_origin_router_preserves_hls_and_session_release() {
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", upstream_listener.local_addr().unwrap());
    let upstream_task = tokio::spawn(async move {
        axum::serve(upstream_listener, Router::new()
            .route("/list.m3u8", get(|| async {
                Response::builder().header("content-type", "application/vnd.apple.mpegurl")
                    .body(Body::from("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:1,\nsegment.m4s\n#EXT-X-ENDLIST\n")).unwrap()
            }))
            .route("/image", get(|| async { "fixture-image" })))
            .await.unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let manager = Arc::new(PluginManager::with_mode(dir.path().into(), Some(false)).unwrap());
    let router = MediaSessions::http_router(&manager).unwrap();
    assert!(
        MediaSessions::http_router(&manager).is_err(),
        "传输方式只能在启动时选定一次"
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = format!(
        r#"
export const meta={{id:"fixture.server-transport",name:"同源测试",version:"1.0.0",protocol:1,allowInsecureHttp:true}};
export default hg=>({{media:{{getDetail(){{}},resolvePlayback(){{return {{streams:[{{url:"{upstream}/list.m3u8",format:"hls"}}]}};}}}}}});
"#
    );
    manager.import_code(source, None, false).await.unwrap();
    let client = reqwest::Client::new();
    assert!(!manager.sessions.has_sessions());
    let assets = manager
        .prepare_assets(
            "fixture.server-transport",
            vec![json!(format!("{upstream}/image"))],
        )
        .await
        .unwrap();
    assert!(
        manager.sessions.has_sessions(),
        "图片批次也占用全局能力快照"
    );
    let image = assets["urls"][0].as_str().unwrap();
    assert!(image.starts_with("/hpp/"));
    let response = client.get(format!("{base}{image}")).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response
        .headers()
        .contains_key("access-control-allow-origin"));
    assert_eq!(response.text().await.unwrap(), "fixture-image");
    manager
        .sessions
        .release(assets["sessionId"].as_str().unwrap());
    assert!(!manager.sessions.has_sessions());
    let media = manager
        .prepare_media(
            "fixture.server-transport",
            json!({"mediaId":"one","episodeId":"ep","reason":"play"}),
            0,
            None,
            "server-hls".into(),
        )
        .await
        .unwrap();
    assert!(media.url.starts_with("/hpp/"));
    let response = client
        .get(format!("{base}{}", media.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response
        .headers()
        .contains_key("access-control-allow-origin"));
    let playlist = response.text().await.unwrap();
    assert!(playlist.contains("URI=\"/hpp/"));
    assert!(!playlist.contains(&upstream));
    assert!(manager.sessions.has_sessions());
    manager
        .sessions
        .activity(&media.session_id, false, None)
        .unwrap();
    assert!(manager.sessions.has_sessions(), "暂停不代表会话已释放");
    manager.sessions.release(&media.session_id);
    assert!(!manager.sessions.has_sessions());
    assert_eq!(
        client
            .get(format!("{base}{}", media.url))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    task.abort();
    upstream_task.abort();
}
