mod database;

use std::{env, error::Error, io, net::SocketAddr, process::ExitCode, time::Duration};

use nas_core::Config;
use nas_files::Root;
use sqlx::SqlitePool;
use tokio::{
    net::TcpListener,
    signal::unix::{Signal, SignalKind, signal},
};
use tower::ServiceBuilder;
use tower_http::{
    compression::CompressionLayer, services::ServeDir, set_header::SetResponseHeaderLayer,
};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if let Err(error) = init_logging() {
        eprintln!("无法初始化日志：{error}");
        return ExitCode::FAILURE;
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %error, cause = ?error.source(), "nasd 启动或运行失败");
            ExitCode::FAILURE
        }
    }
}

fn init_logging() -> Result<(), Box<dyn Error + Send + Sync>> {
    let directives = match env::var("RUST_LOG") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(error.into()),
    };
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse(directives)?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .json()
        .try_init()
}

async fn run() -> Result<(), Box<dyn Error>> {
    let config = Config::from_env()?;
    if let Some(dist) = &config.web_dist
        && !dist.join("index.html").is_file()
    {
        return Err(
            io::Error::new(io::ErrorKind::NotFound, "NASD_WEB_DIST 中缺少 index.html").into(),
        );
    }
    let terminate = signal(SignalKind::terminate())?;
    let listener = TcpListener::bind(config.listen).await?;
    let files_root = match &config.files_root {
        Some(path) => match Root::new(path) {
            Ok(root) => Some(root),
            Err(error) => {
                tracing::error!(path = %path.display(), %error, "文件中心共享根目录不可用");
                return Err(error.into());
            }
        },
        None => {
            tracing::info!("未配置 NASD_FILES_ROOT，文件接口将以 503 响应");
            None
        }
    };
    let database = database::open(&config.database).await?;
    if let Err(error) = nas_api::recover_interrupted_jobs(&database).await {
        tracing::error!(error = %error, "无法恢复重启前的任务状态");
    }
    match nas_api::prune_audit_events(&database, config.audit_retention_days).await {
        Ok(removed) if removed > 0 => tracing::info!(
            removed,
            retention_days = config.audit_retention_days,
            "已清理超出保留期的审计事件"
        ),
        Ok(_) => {}
        Err(error) => tracing::error!(error = %error, "无法清理过期审计事件"),
    }
    spawn_audit_prune(database.clone(), config.audit_retention_days);
    let shutdown = tokio_util::sync::CancellationToken::new();
    let router = nas_api::router_with_monitoring(
        env!("CARGO_PKG_VERSION"),
        database.clone(),
        config.privd_socket,
        config.trusted_proxies,
        nas_api::MonitoringOptions {
            interval: config.metrics_interval,
            shutdown: shutdown.clone(),
        },
        files_root,
    );
    let router = match config.web_dist {
        Some(dist) => {
            // 静态资源（18 MB WASM）在移动网络下必须压缩传输；只压缩静态 fallback，
            // 不影响 API 与 SSE。
            let static_files = ServiceBuilder::new()
                .layer(
                    CompressionLayer::new()
                        .gzip(true)
                        .br(true)
                        .quality(tower_http::compression::CompressionLevel::Fastest),
                )
                .layer(SetResponseHeaderLayer::overriding(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("no-cache"),
                ))
                .service(ServeDir::new(dist));
            router.fallback_service(static_files)
        }
        None => router,
    };
    tracing::info!(listen = %listener.local_addr()?, version = env!("CARGO_PKG_VERSION"), "nasd 已就绪");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        wait_for_shutdown(terminate).await;
        shutdown.cancel();
    })
    .await?;
    database.close().await;
    tracing::info!("nasd 已停止");
    Ok(())
}

/// 启动时已清理一次，之后每 24 小时清理一次过期审计事件。
fn spawn_audit_prune(database: SqlitePool, retention_days: u32) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        interval.tick().await;
        loop {
            interval.tick().await;
            match nas_api::prune_audit_events(&database, retention_days).await {
                Ok(0) => {}
                Ok(removed) => {
                    tracing::info!(removed, retention_days, "已清理超出保留期的审计事件");
                }
                Err(error) => tracing::warn!(error = %error, "定时清理过期审计事件失败"),
            }
        }
    });
}

async fn wait_for_shutdown(mut terminate: Signal) {
    tokio::select! {
        _ = terminate.recv() => {},
        result = tokio::signal::ctrl_c() => {
            if let Err(error) = result {
                tracing::warn!(error = %error, "无法监听中断信号");
            }
        },
    }
}
