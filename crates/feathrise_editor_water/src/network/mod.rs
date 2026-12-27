//! 水位修改、河流与瀑布的连接、预检和预览共用同一份场景水网。
mod connections;
mod preview;
mod validation;

use feathrise_editor_scene_queries::water::WaterNetwork;

pub const NETWORK: WaterNetwork = WaterNetwork {
    sync: connections::sync_water_network_connections,
    validate: validation::validate_intermediate_water,
    endpoint_height: connections::endpoint_height,
    set_level: connections::set_water_level,
    build_preview: preview::build,
};
