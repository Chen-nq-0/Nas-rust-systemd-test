//! 系统指标查询。

use nas_protocol::{SYSTEM_METRICS_PATH, SystemMetricsResponse};

use super::http::get_json;

pub(crate) async fn fetch() -> Result<SystemMetricsResponse, String> {
    get_json(SYSTEM_METRICS_PATH).await
}
