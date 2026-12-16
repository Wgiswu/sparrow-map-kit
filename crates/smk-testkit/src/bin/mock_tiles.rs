use clap::Parser;
use smk_testkit::{MockConfig, MockServer};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "mock-tiles", about = "SparrowMapKit 本地 Mock 瓦片服务器")]
struct Cli {
    /// 监听端口
    #[arg(long, default_value_t = 18080)]
    port: u16,
    /// 可选 TOML 配置文件路径
    #[arg(long)]
    config: Option<PathBuf>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let cfg = if let Some(path) = cli.config {
        let text = std::fs::read_to_string(&path).expect("读取配置文件失败");
        toml::from_str(&text).expect("解析配置文件失败")
    } else {
        MockConfig::default()
    };

    let addr = format!("127.0.0.1:{}", cli.port);
    let srv = MockServer::start_on(&addr, cfg).await;
    println!("Mock tile server listening on {}", srv.url_template());
    let _ = tokio::signal::ctrl_c().await;
}
