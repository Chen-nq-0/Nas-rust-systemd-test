use axum::{
    Json,
    http::{StatusCode, header::RETRY_AFTER},
    response::{IntoResponse, Response},
};
use nas_protocol::{ErrorCode, ErrorDetail, ErrorResponse};

#[derive(Debug)]
pub(crate) enum ApiError {
    NotFound,
    /// 领域对象（例如共享）不存在，用于区别于路由缺失的通用 404。
    ShareNotFound,
    MethodNotAllowed,
    DatabaseUnavailable,
    PrivdUnavailable,
    SambaUnavailable,
    NetworkUnavailable,
    ShareApplyPending,
    /// 网络变更结果不确定：特权助手可能已回滚，但无法确认。
    NetworkApplyUncertain,
    NetworkTransactionNotFound,
    FilesUnavailable,
    FilesIo,
    StorageUnavailable,
    Unauthorized(&'static str),
    Forbidden(&'static str),
    Conflict(&'static str),
    /// 带具体原因的冲突（例如挂载失败详情），用于存储操作。
    ConflictMessage(String),
    Validation(String),
    RateLimited {
        retry_after_seconds: u64,
    },
    Internal,
}

impl ApiError {
    pub(crate) fn validation(message: &'static str) -> Self {
        Self::Validation(message.to_owned())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "未找到请求的 API".to_owned(),
            ),
            Self::ShareNotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "共享不存在或已被删除".to_owned(),
            ),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::MethodNotAllowed,
                "API 不支持此 HTTP 方法".to_owned(),
            ),
            Self::DatabaseUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "数据库暂不可用，请稍后重试".to_owned(),
            ),
            Self::FilesUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "文件中心未配置共享根目录".to_owned(),
            ),
            Self::StorageUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "无法读取存储信息，请稍后重试".to_owned(),
            ),
            Self::FilesIo => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "文件操作失败，请稍后重试".to_owned(),
            ),
            Self::PrivdUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "特权助手不可用".to_owned(),
            ),
            Self::NetworkUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "无法读取网络信息，请稍后重试".to_owned(),
            ),
            Self::SambaUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "Samba 未安装或服务不可用".to_owned(),
            ),
            Self::ShareApplyPending => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "共享配置的应用结果待确认，请重试原操作".to_owned(),
            ),
            Self::NetworkApplyUncertain => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::ServiceUnavailable,
                "网络变更结果不确定，请立即检查管理连接或通过 SSH 核对网络".to_owned(),
            ),
            Self::NetworkTransactionNotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "网络事务不存在或已过期".to_owned(),
            ),
            Self::Unauthorized(message) => (
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                message.to_owned(),
            ),
            Self::Forbidden(message) => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                message.to_owned(),
            ),
            Self::Conflict(message) => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                message.to_owned(),
            ),
            Self::ConflictMessage(message) => (StatusCode::CONFLICT, ErrorCode::Conflict, message),
            Self::Validation(message) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::Validation,
                message,
            ),
            Self::RateLimited {
                retry_after_seconds,
            } => {
                let body = ErrorResponse {
                    error: ErrorDetail {
                        code: ErrorCode::RateLimited,
                        message: "登录失败次数过多，请稍后重试".to_owned(),
                    },
                };
                let mut response = (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response();
                if let Ok(value) = retry_after_seconds.to_string().parse() {
                    response.headers_mut().insert(RETRY_AFTER, value);
                }
                return response;
            }
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "服务器内部错误，请稍后重试".to_owned(),
            ),
        };
        (
            status,
            Json(ErrorResponse {
                error: ErrorDetail { code, message },
            }),
        )
            .into_response()
    }
}
