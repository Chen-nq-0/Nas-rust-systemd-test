//! 文件中心：浏览、预览、下载、分片上传与回收站。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    body::Body,
    extract::{Path as UrlPath, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use nas_files::{FileError, Root};
use nas_protocol::{
    ErrorResponse, FILE_TRASH_PATH, FILE_UPLOADS_PATH, FILES_PATH, FileEntry, FilesResponse,
    ListOrder, ListSort, PathRequest, PreviewResponse, RenameRequest, TransferRequest, TrashEntry,
    TrashResponse, UploadChunkResponse, UploadStartRequest, UploadStartResponse,
    UploadStatusResponse, UserRole, UserSummary,
};
use serde::Deserialize;
use tokio::{io::AsyncWriteExt, sync::Mutex};
use tokio_util::io::ReaderStream;

use crate::{ApiState, audit, error::ApiError};

const MAX_CHUNK: usize = 8 * 1024 * 1024;
const SESSION_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone)]
pub(crate) struct FileService {
    root: Option<Arc<Root>>,
    uploads: Arc<Mutex<HashMap<String, Upload>>>,
}

struct Upload {
    path: PathBuf,
    temp: PathBuf,
    received: u64,
    created: Instant,
}

impl FileService {
    pub(crate) fn new(root: Option<Root>) -> Self {
        Self {
            root: root.map(Arc::new),
            uploads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn root(&self) -> Result<Arc<Root>, ApiError> {
        self.root.clone().ok_or(ApiError::FilesUnavailable)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ListQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    sort: Option<ListSort>,
    #[serde(default)]
    order: Option<ListOrder>,
    #[serde(default)]
    page: Option<u32>,
    #[serde(default)]
    page_size: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PathQuery {
    #[serde(default)]
    path: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChunkQuery {
    offset: u64,
}

fn map(error: FileError) -> ApiError {
    match error {
        FileError::InvalidPath => ApiError::Validation("路径无效或超出授权目录".to_owned()),
        FileError::Symlink => ApiError::Validation("不允许通过符号链接访问".to_owned()),
        FileError::NotFound => ApiError::NotFound,
        FileError::Exists => ApiError::Conflict("目标已存在"),
        FileError::NotDirectory => ApiError::Validation("目标不是目录".to_owned()),
        FileError::IsDirectory => ApiError::Validation("目标是目录".to_owned()),
        FileError::CrossDevice => ApiError::Validation("跨设备移动不受支持，请改用复制".to_owned()),
        FileError::Io(error) => {
            tracing::warn!(%error, "文件操作失败");
            ApiError::FilesIo
        }
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, FileError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|error| {
            tracing::error!(%error, "文件操作任务失败");
            ApiError::FilesIo
        })?
        .map_err(map)
}

fn writable(user: &UserSummary) -> Result<(), ApiError> {
    if user.role == UserRole::Readonly {
        return Err(ApiError::Forbidden("只读账号不能修改文件"));
    }
    Ok(())
}

fn record(
    state: &ApiState,
    user: &UserSummary,
    action: &'static str,
    target: &str,
    detail: Option<String>,
) {
    let database = state.database.clone();
    let user = user.clone();
    let target = target.to_owned();
    tokio::spawn(async move {
        audit::record(
            &database,
            audit::AuditRecord {
                actor_id: Some(&user.id),
                actor_name: &user.username,
                action,
                target: Some(&target),
                outcome: nas_protocol::AuditOutcome::Success,
                detail,
                source_ip: None,
            },
        )
        .await;
    });
}

#[utoipa::path(get, path = FILES_PATH, security(("cookieAuth" = [])),
    params(("path" = Option<String>, Query), ("sort" = Option<String>, Query), ("order" = Option<String>, Query), ("page" = Option<u32>, Query), ("page_size" = Option<u32>, Query)),
    responses((status = 200, body = FilesResponse), (status = 401, body = ErrorResponse), (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn list(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
    Query(query): Query<ListQuery>,
) -> Result<Json<FilesResponse>, ApiError> {
    let root = state.files.root()?;
    let sort = query.sort.unwrap_or(ListSort::Name);
    let order = query.order.unwrap_or(ListOrder::Ascending);
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(100).clamp(1, 200);
    let path = query.path.clone();
    let (entries, total) = blocking(move || root.list(&path, sort, order, page, page_size)).await?;
    Ok(Json(FilesResponse {
        path: query.path,
        entries,
        total,
        page,
        page_size,
    }))
}

#[utoipa::path(get, path = "/api/v1/files/preview", security(("cookieAuth" = [])),
    params(("path" = String, Query)),
    responses((status = 200, body = PreviewResponse), (status = 401, body = ErrorResponse), (status = 404, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn preview(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
    Query(query): Query<PathQuery>,
) -> Result<Json<PreviewResponse>, ApiError> {
    let root = state.files.root()?;
    let path = query.path;
    Ok(Json(blocking(move || root.preview(&path)).await?))
}

#[utoipa::path(get, path = "/api/v1/files/download", security(("cookieAuth" = [])),
    params(("path" = String, Query)),
    responses((status = 200, description = "文件流"), (status = 401, body = ErrorResponse), (status = 404, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn download(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
    Query(query): Query<PathQuery>,
) -> Result<Response, ApiError> {
    let root = state.files.root()?;
    let relative = query.path;
    let name = relative.rsplit('/').next().unwrap_or("download").to_owned();
    let path = {
        let relative = relative.clone();
        blocking(move || {
            let preview = root.preview(&relative)?;
            if preview.entry.kind != nas_protocol::FileKind::File {
                return Err(FileError::IsDirectory);
            }
            Ok::<_, FileError>(root.path().join(&preview.entry.path))
        })
        .await?
    };
    let file = tokio::fs::File::open(&path).await.map_err(|error| {
        tracing::warn!(%error, "无法打开下载文件");
        ApiError::FilesIo
    })?;
    let length = file.metadata().await.map(|metadata| metadata.len()).ok();
    let body = Body::from_stream(ReaderStream::new(file));
    let disposition = format!("attachment; filename*=UTF-8''{}", encode_component(&name));
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_DISPOSITION,
        header::HeaderValue::from_str(&disposition).map_err(|_| ApiError::Internal)?,
    );
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    if let Some(length) = length
        && let Ok(value) = header::HeaderValue::from_str(&length.to_string())
    {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    Ok(response)
}

fn encode_component(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[utoipa::path(post, path = FILES_PATH, security(("cookieAuth" = [])),
    request_body = PathRequest,
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn mkdir(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<PathRequest>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let path = payload.path;
    let entry = blocking(move || root.mkdir(&path)).await?;
    record(&state, &current, "file.mkdir", &entry.path, None);
    Ok(Json(entry))
}

#[utoipa::path(post, path = "/api/v1/files/rename", security(("cookieAuth" = [])),
    request_body = RenameRequest,
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn rename(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<RenameRequest>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let (path, name) = (payload.path, payload.name);
    let entry = blocking(move || root.rename(&path, &name)).await?;
    record(&state, &current, "file.rename", &entry.path, None);
    Ok(Json(entry))
}

#[utoipa::path(post, path = "/api/v1/files/move", security(("cookieAuth" = [])),
    request_body = TransferRequest,
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn move_to(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<TransferRequest>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let (from, to) = (payload.from, payload.to);
    let source = from.clone();
    let entry = blocking(move || root.move_to(&from, &to)).await?;
    record(
        &state,
        &current,
        "file.move",
        &entry.path,
        Some(format!("from={source}")),
    );
    Ok(Json(entry))
}

#[utoipa::path(post, path = "/api/v1/files/copy", security(("cookieAuth" = [])),
    request_body = TransferRequest,
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn copy(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<TransferRequest>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let (from, to) = (payload.from, payload.to);
    let source = from.clone();
    let entry = blocking(move || root.copy(&from, &to)).await?;
    record(
        &state,
        &current,
        "file.copy",
        &entry.path,
        Some(format!("from={source}")),
    );
    Ok(Json(entry))
}

#[utoipa::path(delete, path = FILES_PATH, security(("cookieAuth" = [])),
    params(("path" = String, Query)),
    responses((status = 200, body = TrashEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn delete(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Query(query): Query<PathQuery>,
) -> Result<Json<TrashEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let path = query.path;
    let entry = blocking(move || root.delete(&path)).await?;
    record(
        &state,
        &current,
        "file.trash",
        &entry.original_path,
        Some(format!("id={}", entry.id)),
    );
    Ok(Json(entry))
}

#[utoipa::path(get, path = FILE_TRASH_PATH, security(("cookieAuth" = [])),
    responses((status = 200, body = TrashResponse), (status = 401, body = ErrorResponse)))]
pub(crate) async fn trash(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<TrashResponse>, ApiError> {
    let root = state.files.root()?;
    Ok(Json(TrashResponse {
        entries: blocking(move || root.trash()).await?,
    }))
}

#[utoipa::path(post, path = "/api/v1/files/trash/restore", security(("cookieAuth" = [])),
    request_body = PathRequest,
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse)))]
pub(crate) async fn restore(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<PathRequest>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let id = payload.path;
    let entry = blocking(move || root.restore(&id)).await?;
    record(&state, &current, "file.restore", &entry.path, None);
    Ok(Json(entry))
}

#[utoipa::path(delete, path = "/api/v1/files/trash/{id}", security(("cookieAuth" = [])),
    params(("id" = String, Path)),
    responses((status = 204), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 404, body = ErrorResponse)))]
pub(crate) async fn purge(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let target = id.clone();
    blocking(move || root.purge(&target)).await?;
    record(&state, &current, "file.purge", &id, None);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = FILE_UPLOADS_PATH, security(("cookieAuth" = [])),
    request_body = UploadStartRequest,
    responses((status = 200, body = UploadStartResponse), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn upload_start(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Json(payload): Json<UploadStartRequest>,
) -> Result<Json<UploadStartResponse>, ApiError> {
    writable(&current)?;
    let root = state.files.root()?;
    let relative = payload.path;
    let target = {
        let relative = relative.clone();
        let root = root.clone();
        blocking(move || root.upload_target(&relative)).await?
    };
    let directory = blocking({
        let root = root.clone();
        move || root.upload_dir().map_err(FileError::Io)
    })
    .await?;
    let id = new_id().map_err(|error| {
        tracing::error!(%error, "无法生成上传标识");
        ApiError::Internal
    })?;
    let temp = directory.join(format!("{id}.part"));
    tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "无法创建上传临时文件");
            ApiError::FilesIo
        })?;
    let mut uploads = state.files.uploads.lock().await;
    uploads.retain(|_, upload| upload.created.elapsed() < SESSION_TTL);
    uploads.insert(
        id.clone(),
        Upload {
            path: target,
            temp,
            received: 0,
            created: Instant::now(),
        },
    );
    record(
        &state,
        &current,
        "file.upload_start",
        &relative,
        Some(format!("id={id}")),
    );
    Ok(Json(UploadStartResponse { id, received: 0 }))
}

#[utoipa::path(put, path = "/api/v1/files/uploads/{id}", security(("cookieAuth" = [])),
    params(("id" = String, Path), ("offset" = u64, Query)),
    responses((status = 200, body = UploadChunkResponse), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse), (status = 413, description = "分片过大")))]
pub(crate) async fn upload_chunk(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<ChunkQuery>,
    body: axum::body::Bytes,
) -> Result<Json<UploadChunkResponse>, ApiError> {
    writable(&current)?;
    if body.len() > MAX_CHUNK {
        return Err(ApiError::Validation("单个分片不能超过 8 MiB".to_owned()));
    }
    let mut uploads = state.files.uploads.lock().await;
    let Some(upload) = uploads.get_mut(&id) else {
        return Err(ApiError::NotFound);
    };
    if query.offset != upload.received {
        return Err(ApiError::Conflict(
            "分片偏移与已接收字节不一致，请先查询上传状态",
        ));
    }
    let mut file = tokio::fs::OpenOptions::new()
        .append(true)
        .open(&upload.temp)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "无法打开上传临时文件");
            ApiError::FilesIo
        })?;
    if let Err(error) = file.write_all(&body).await {
        tracing::warn!(%error, "写入上传分片失败");
        return Err(ApiError::FilesIo);
    }
    upload.received += body.len() as u64;
    Ok(Json(UploadChunkResponse {
        received: upload.received,
    }))
}

#[utoipa::path(get, path = "/api/v1/files/uploads/{id}", security(("cookieAuth" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = UploadStatusResponse), (status = 401, body = ErrorResponse), (status = 404, body = ErrorResponse)))]
pub(crate) async fn upload_status(
    State(state): State<ApiState>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<UploadStatusResponse>, ApiError> {
    let uploads = state.files.uploads.lock().await;
    let upload = uploads.get(&id).ok_or(ApiError::NotFound)?;
    let relative = upload
        .path
        .strip_prefix(state.files.root()?.path())
        .unwrap_or(&upload.path)
        .to_string_lossy()
        .into_owned();
    Ok(Json(UploadStatusResponse {
        id,
        path: relative,
        received: upload.received,
    }))
}

#[utoipa::path(post, path = "/api/v1/files/uploads/{id}/commit", security(("cookieAuth" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = FileEntry), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse), (status = 404, body = ErrorResponse)))]
pub(crate) async fn upload_commit(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<FileEntry>, ApiError> {
    writable(&current)?;
    let upload = {
        let mut uploads = state.files.uploads.lock().await;
        uploads.remove(&id).ok_or(ApiError::NotFound)?
    };
    let root = state.files.root()?;
    let target = upload.path.clone();
    let temp = upload.temp.clone();
    let entry = tokio::task::spawn_blocking(move || -> Result<FileEntry, ApiError> {
        nas_files::sync_path(&temp).map_err(|error| {
            tracing::warn!(%error, "无法同步上传临时文件");
            ApiError::FilesIo
        })?;
        root.upload_target(&relative_of(&root, &target)?)
            .map_err(map)?;
        std::fs::rename(&temp, &target).map_err(|error| {
            tracing::warn!(%error, "无法提交上传文件");
            ApiError::FilesIo
        })?;
        root.entry_for(&target).map_err(map)
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "上传提交任务失败");
        ApiError::FilesIo
    })??;
    record(&state, &current, "file.upload", &entry.path, None);
    Ok(Json(entry))
}

fn relative_of(root: &Root, target: &Path) -> Result<String, ApiError> {
    target
        .strip_prefix(root.path())
        .map(|relative| relative.to_string_lossy().into_owned())
        .map_err(|_| ApiError::FilesIo)
}

#[utoipa::path(delete, path = "/api/v1/files/uploads/{id}", security(("cookieAuth" = [])),
    params(("id" = String, Path)),
    responses((status = 204), (status = 401, body = ErrorResponse), (status = 404, body = ErrorResponse)))]
pub(crate) async fn upload_cancel(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    writable(&current)?;
    let upload = state
        .files
        .uploads
        .lock()
        .await
        .remove(&id)
        .ok_or(ApiError::NotFound)?;
    if let Err(error) = tokio::fs::remove_file(&upload.temp).await {
        tracing::warn!(%error, "无法删除上传临时文件");
    }
    record(&state, &current, "file.upload_cancel", &id, None);
    Ok(StatusCode::NO_CONTENT)
}

fn new_id() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}
