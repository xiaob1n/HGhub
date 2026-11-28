//! 服务器适配只收窄远程访问边界，插件执行仍复用 HPP 核心。
mod access;
mod command;
mod config;

use axum::{extract::DefaultBodyLimit, middleware, routing::post, Router};
use hghub_hpp::{media::MediaSessions, network_policy, proxy, PluginManager};
use serde_json::json;
use std::{io::Write, sync::Arc};
use tower_http::services::ServeDir;

fn router(config: &config::Config, manager: Arc<PluginManager>) -> hghub_hpp::Result<Router> {
    let state = Arc::new(command::State::new(manager.clone()));
    Ok(Router::new()
        .route("/api/command", post(command::handle))
        .with_state(state)
        .merge(MediaSessions::http_router(&manager)?)
        .fallback_service(ServeDir::new(&config.static_dir))
        // JSON 转义和命令外壳另占空间；核心仍执行自己的参数与源码上限。
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        // 必须包住静态文件、方法错误和 404，不能只对命令路由鉴权。
        .layer(middleware::from_fn_with_state(
            config.access.clone(),
            access::protect,
        )))
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = config::Config::from_env()?;
    std::fs::create_dir_all(&config.data_dir)?;
    network_policy::bind_security(&config.data_dir);
    proxy::bind(&config.data_dir);
    let manager = Arc::new(PluginManager::open(config.data_dir.join("hpp"))?.remote_imports_only());
    // 不提前初始化插件；首个浏览器命令先登记实际播放能力。
    let app = router(&config, manager)?;
    let listener = tokio::net::TcpListener::bind(&config.bind).await?;
    println!(
        "{}",
        json!({"ready": true, "address": listener.local_addr()?.to_string()})
    );
    std::io::stdout().flush()?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let interrupt = async { tokio::signal::ctrl_c().await.expect("无法监听退出信号") };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("无法监听终止信号")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = interrupt => {}, _ = terminate => {} }
}

#[cfg(test)]
mod tests;
