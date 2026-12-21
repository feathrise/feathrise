//! 应用变换和整组手柄共用作者记录，后台只返回待采用的候选。
use bevy::prelude::*;
use feathrise_scene_content::{SceneId, ScenePlacementRecord, TerrainObjectTransform};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApplyPart {
    #[default]
    Position,
    Rotation,
    Scale,
    RotationScale,
    All,
}

impl ApplyPart {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Position => "位置",
            Self::Rotation => "旋转",
            Self::Scale => "缩放",
            Self::RotationScale => "旋转和缩放",
            Self::All => "全部变换",
        }
    }

    // 场景摆放和源 GLB 必须使用同一组分量，组合项保留位置。
    pub const fn components(self) -> (bool, bool, bool) {
        match self {
            Self::Position => (true, false, false),
            Self::Rotation => (false, true, false),
            Self::Scale => (false, false, true),
            Self::RotationScale => (false, true, true),
            Self::All => (true, true, true),
        }
    }
}

pub struct Candidate {
    pub record: ScenePlacementRecord,
    pub transform: Transform,
}

pub struct GroupSource {
    pub index: usize,
    pub before: ScenePlacementRecord,
    pub frame: TerrainObjectTransform,
    pub bounds: Rect, // patch使用所属源局部范围，不能拿场景容器裁掉合法洞口。
}

pub struct GroupTransform {
    pub apply: Vec<(usize, ScenePlacementRecord)>,
    pub changed: Vec<(usize, ScenePlacementRecord, ScenePlacementRecord)>,
}

/// 地形采样器还服务建筑、院落及草稿保存。手柄只借用同一份冻结采样器来更新普通成员的离地量。
#[derive(Resource, Clone, Copy)]
pub struct TransformOperations {
    pub bake: fn(
        &ScenePlacementRecord,
        &SceneId,
        Rect,
        ApplyPart,
        Option<PathBuf>,
    ) -> Result<Option<Candidate>, String>,
    pub group: fn(
        Vec<GroupSource>,
        Transform,
        Vec3,
        &SceneId,
        &dyn Fn(&mut ScenePlacementRecord) -> Result<(), String>,
    ) -> Result<GroupTransform, String>,
}
