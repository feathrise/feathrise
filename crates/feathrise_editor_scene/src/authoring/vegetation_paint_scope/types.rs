//! 场景侧只保留按压状态及已提交的历史，后台笔划和像素所有权由植被协议约定。
use super::super::terrain_ground::CursorIdentity;
pub(super) use feathrise_editor_scene_model::vegetation::scope::{Batch, CrossBrush, Dab, PreparedCanvas, Target, Transaction};
pub(crate) use feathrise_editor_scene_model::vegetation::scope::VegetationValues;
use feathrise_scene_content::{SceneVegetationPaintGroup, TerrainId};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PaintScope {
    #[default]
    Current,
    Cross,
}

#[derive(Clone)]
/// 外部作者只携带该历史值；内容和创建仍由普通编辑器自己的受检事务掌握。
pub struct VegetationPaintChange {
    pub(crate) before_groups: Arc<[SceneVegetationPaintGroup]>,
    pub(crate) after_groups: Arc<[SceneVegetationPaintGroup]>,
    // None 是场景根画布。批量更换可和地形私有画布共同形成一次历史。
    pub(crate) canvases: BTreeMap<Option<TerrainId>, (VegetationValues, VegetationValues)>,
}
impl VegetationPaintChange {
    /// 完整R8历史共用现有预算，按Arc身份计费，不在帧路径扫描像素。
    pub(crate) fn buffers(&self) -> impl Iterator<Item = &Arc<Vec<u8>>> {
        self.canvases
            .values()
            .flat_map(|(a, b)| [a, b])
            .flat_map(|v| {
                v.authors
                    .values()
                    .chain(v.outputs.values())
                    .chain(v.conflicts.values().map(|c| &c.pixels))
            })
    }
}

pub(super) struct Press {
    pub identity: CursorIdentity,
    pub authority: u64,
    pub group: String,
    pub radius: f32,
    pub strength: f32,
    pub erase: bool,
    pub groups: Arc<[SceneVegetationPaintGroup]>,
    pub objects: Arc<[feathrise_scene_content::SceneTerrainObject]>,
    pub hidden: Arc<BTreeSet<TerrainId>>,
    pub locked: BTreeSet<TerrainId>,
}
