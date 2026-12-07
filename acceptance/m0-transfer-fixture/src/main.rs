//! M0 同源文件传输验证服务。上传内容只用于计算校验值。

use std::{error::Error, net::SocketAddr, path::PathBuf, time::Duration};

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use futures_util::StreamExt;
use tower_http::services::ServeDir;

const UPLOAD_LIMIT: usize = 1024 * 1024;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_SAMPLE: &str = "Rust NAS M0 同源下载\n文件内容校验 2026-12-07\n";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let address: SocketAddr = args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .ok_or("需要预览监听地址和 dist 目录")?
        .parse()?;
    let dist = PathBuf::from(args.next().ok_or("需要 dist 目录")?);
    if !dist.join("index.html").is_file() || args.next().is_some() {
        return Err("请指定包含 index.html 的 Trunk release 目录".into());
    }
    let routes = Router::new()
        .route("/m0-transfer/upload", post(upload))
        .route("/m0-transfer/download", get(download))
        .fallback_service(ServeDir::new(dist));
    let listener = tokio::net::TcpListener::bind(address).await?;
    println!("M0 文件传输预览监听 {}", listener.local_addr()?);
    axum::serve(listener, routes).await?;
    Ok(())
}

async fn upload(body: Body) -> Result<String, StatusCode> {
    tokio::time::timeout(UPLOAD_TIMEOUT, digest_body(body))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
}

async fn digest_body(body: Body) -> Result<String, StatusCode> {
    let mut stream = body.into_data_stream();
    let mut size = 0;
    let mut digest = 0xcbf2_9ce4_8422_2325_u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
        if chunk.len() > UPLOAD_LIMIT - size {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        size += chunk.len();
        for byte in chunk {
            digest ^= u64::from(byte);
            digest = digest.wrapping_mul(0x100_0000_01b3);
        }
    }
    Ok(format!("{size} {digest:016x}\n"))
}

async fn download() -> impl IntoResponse {
    (
        [(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"rust-nas-check.txt\"",
        )],
        DOWNLOAD_SAMPLE,
    )
}
