//! 源模型逐帧扫描票据。仅直接图元需要宿主按当前场景草稿复核旧目录。
use super::{SourceGlbEdits, SourceGlbGeometryProjection, SourceNodeAddress};
use crate::tree::main_file::{MainFile, MainSceneNode};
use std::{collections::LinkedList, sync::Arc};
use bevy::{asset::AssetId, prelude::*, world_serialization::{InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner}};
use feathrise_scene::{AuthoringVersion, ScenePlacementInstance};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget};
use feathrise_editor_mesh_projection_model::instance_scan::{CapturedNode, InstanceNodeScan, SceneWatch};

#[derive(Resource, Clone, Copy)]
pub struct SourceInstanceBackend(pub fn(&mut World, &mut SourceInstanceScan, usize)
    -> Result<Option<LinkedList<CapturedInstance>>, String>);

pub struct CurrentRoot {
    pub identity: RootIdentity,
    pub scanner: InstanceNodeScan,
}

/// 来源路径相同不代表实例同代；活动门、作者快照及实际 World 都需要保持一致。
pub struct RootIdentity {
    pub entity: Entity,
    pub scene: SceneId,
    pub placement: String,
    pub author: AuthoringVersion,
    pub kind: RootKind,
    pub active: bool,
    pub pending: bool,
}

pub enum RootKind {
    World { asset: AssetId<WorldAsset>, instance: InstanceId },
    Direct { target: ScenePlacementAssetTarget, node: MainSceneNode, context: MainContext },
}

#[derive(Clone)]
pub struct MainContext {
    pub scene: SceneId,
    pub hash: String,
    pub baseline_content: String,
    pub file: Arc<MainFile>,
    pub source: SourceNodeAddress,
    pub current: fn(&World, &str, &str, &MainSceneNode, &MainContext) -> bool,
}

/// 实例属于打开时的磁盘基线；几何草稿可以换代，其他结构变更必须走完整根重载。
pub fn compatible_draft(edits: &SourceGlbEdits, path: &str, file_hash: &str, baseline_content: &str) -> bool {
    edits.verify_scene(path, Some(file_hash)).is_ok()
        && edits.scene_content_hash(path).as_deref() == Some(baseline_content)
        && edits.version(path).is_none_or(|version| version.original_hash == file_hash
            && matches!(version.geometry_projection, SourceGlbGeometryProjection::Geometry { .. }))
}

/// 同一磁盘摘要的目录可重新构建；Indexed 路径的 Arc 不同时不能仅凭指针否定来源。
pub fn same_baseline_node(a: &MainSceneNode, b: &MainSceneNode) -> bool {
    a.scene == b.scene && a.index == b.index && a.mesh == b.mesh
}

pub struct CapturedInstance {
    pub root: RootIdentity,
    pub node: CapturedNode,
}

impl RootIdentity {
    pub fn matches(&self, world: &World, path: &str) -> bool {
        let Some(placement) = world.get::<ScenePlacementInstance>(self.entity) else { return false; };
        let same = placement.scene_id() == &self.scene && placement.id() == self.placement
            && placement.asset_path() == path && placement.authoring_version() == self.author
            && placement.is_active() == self.active && placement.is_pending() == self.pending;
        if !same { return false; }
        match &self.kind {
            RootKind::World { asset, instance } =>
                matches!(placement.asset_target(), ScenePlacementAssetTarget::Scene { .. })
                    && world.get::<WorldAssetRoot>(self.entity).is_some_and(|value| value.0.id() == *asset)
                    && world.get::<WorldInstance>(self.entity).is_some_and(|value| **value == *instance)
                    && world.get_resource::<WorldInstanceSpawner>()
                        .is_some_and(|spawner| spawner.instance_is_ready(*instance)),
            RootKind::Direct { target, node, context } => {
                placement.asset_target() == *target && (context.current)(world, path, placement.id(), node, context)
            }
        }
    }
}

/// 每个任务只逐帧捕获一个实例，所选实例和其他同源摆放复用这个过程。
pub struct SourceInstanceScan {
    pub watch: SceneWatch,
    pub scene: SceneId,
    pub path: String,
    pub node: usize,
    pub primitive_count: usize,
    pub selected_root: Entity,
    pub selected_node: Entity,
    pub main: Option<MainContext>,
    pub current: Option<CurrentRoot>,
}
