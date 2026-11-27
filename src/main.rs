use std::{net::SocketAddr, process::ExitCode};

use cyrene_api::{app, config::Config, state::AppState};
use tokio::{net::TcpListener, signal};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("昔枢启动失败：{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let executable = std::env::current_exe()?;
    let base = executable.parent().ok_or("无法取得二进制所在目录")?;
    let (config, generated) = Config::load_or_create(base)?;
    let filter = EnvFilter::try_from_default_env().unwrap_or(EnvFilter::try_new(&config.log_level)?);
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();
    if generated { tracing::info!("已生成默认 config.json"); }
    let address: SocketAddr = config.listen.parse()?;
    let state = AppState::load(base, config)?;
    let _data_watcher = match cyrene_api::data_watch::spawn(state.clone(), base.join("data")) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::warn!(%error, "无法启用 data/ 热重载，修改数据后仍需重启");
            None
        }
    };
    let listener = TcpListener::bind(address).await
        .map_err(|e| format!("无法监听 {address}：{e}"))?;
    tracing::info!(listen = %listener.local_addr()?, places = state.places.local_count(), "昔枢 CyreneAPI 已启动");
    axum::serve(listener, app(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("昔枢已退出");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async { let _ = signal::ctrl_c().await; };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
    tracing::info!("收到退出信号，等待在途请求完成");
}
