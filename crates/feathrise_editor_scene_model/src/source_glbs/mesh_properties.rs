//! 源网格属性的数据契约，各通道缺省时分别继承该引用的整件属性。

use feathrise_scene_content::{MeshCollisionLodSettings, MeshDisplayLodSettings, MeshLodMode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SourceMeshHeight {
    FollowTerrain { offset: f32 },
    FixedHeight,
    SnapToGround,
}

// 与配套 SDK 的节点载入合同共用现有 LOD 类型。旧 SDK 仍能正常读取标准 GLB。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceMeshProperties {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<SourceMeshHeight>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_lod: Option<MeshLodMode<MeshDisplayLodSettings>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision_lod: Option<MeshLodMode<MeshCollisionLodSettings>>,
}
