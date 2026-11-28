//! 单人服务器入口：静态界面、命令与媒体共用同一个受认证保护的源。
#[path = "../server/mod.rs"]
mod server;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    server::run().await
}
