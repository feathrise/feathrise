//! 主场景、引用实例和独立模型共用的挂载身份与行绑定。
pub mod asset;
pub mod eyes;
pub use eyes::AssetTreeEyes;
pub mod content;
pub mod style;
pub mod main_file;
pub mod mounted;
pub mod icons;
pub mod lights;
pub mod layers;
pub mod menu;
pub mod search;
pub mod file_search;
pub mod inspector;
pub mod hierarchy;
pub mod wind;
mod types;
mod components;

/// 树行在动态列表之后分配，属性和开关随后绑定本帧目标。
#[derive(bevy::prelude::SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TreeRows;

pub use types::*;
pub use components::*;

/// 每帧场景树构建最多执行的根和网格步骤数。
pub const MAX_GLTF_ENTRY_OPERATIONS_PER_FRAME: usize = 512;
/// 每帧场景树草稿最多新增的拥有型行数，限制节点路径和网格名字符串复制峰值。
pub const MAX_GLTF_ENTRY_ROWS_PER_FRAME: usize = 256;
/// 每帧可见行物化最多遍历/复制的节点路径段；深层网格不能藏在“256行”之内。
pub const MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME: usize = 512;
/// 每帧可见行物化最多复制的字符串字节近似预算；UTF-8名称仍受公共字符硬门保护。
pub const MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME: usize = 128 * 1024;

/// 现有统一树只需区分作者层与层内对象；具体点位/区域/角色类型由实际游戏解释。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomainItemKind { Layer, Object }

/// F12左栏水域对象列表中的作者对象类别；只属于当前编辑会话，不写入场景文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterAuthoringFeatureKind {
    /// 拥有独立R8覆盖与世界Y水位的水平静水体。
    StillWater,
    /// 按上游到下游保存控制点的河流或急流样条。
    River,
    /// 显式连接上下游端点的瀑布水幕。
    Waterfall,
}

/// 场景树的固定作者分类。分类选择不绑定任何成员的作者画布。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthorLayerCategory {
    Water,
    Vegetation,
    Surface,
    Boundary,
}

impl AuthorLayerCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Water => "水域",
            Self::Vegetation => "植被图层",
            Self::Surface => "地表作者层",
            Self::Boundary => "空气墙",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Water => "icons/editor/tree_water.png",
            Self::Vegetation => "icons/editor/tree_leaf.png",
            Self::Surface => "icons/editor/tree_image.png",
            Self::Boundary => "icons/editor/tree_object.png",
        }
    }
}
