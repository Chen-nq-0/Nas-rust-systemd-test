//! 网络只读概览 API。

use nas_protocol::{NETWORK_OVERVIEW_PATH, NetworkOverviewResponse};

use super::http::get_json;

pub(crate) async fn overview() -> Result<NetworkOverviewResponse, String> {
    get_json(NETWORK_OVERVIEW_PATH).await
}
