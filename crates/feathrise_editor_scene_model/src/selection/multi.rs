//! 场景和模型共用按下时的文档、相机和选区。不同宿主只持有各自发布后的行或对象。
use super::query::SelectionFilter;
use crate::viewport::{ViewportHost, ViewportPointerFrame};
use feathrise_editor_animation_model::{gizmo::handles::MoveCamera, media::AssetPreviewModelTarget};
use feathrise_scene_content::SceneId;
use bevy::prelude::*;

pub const MAX_SELECTED: usize = feathrise_scene_content::MAX_COURTYARD_MEMBERS_PER_PRESET;
pub const CAPTURE_BUDGET: usize = 128; // 与已有院落框选一致，只分帧读取作者原点。

/// 冻结文档、目录和显示目标。切标签、重载、换图元或改选树行均应取消尚未发布的框选。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ModelSelectionSource {
    pub revision: u64,
    pub tab: u64,
    pub generation: u64,
    pub target: AssetPreviewModelTarget,
    pub root: Entity,
    pub selection: u64,
    pub visibility: u64,
}

#[derive(Clone, Debug)]
pub struct SelectedMember {
    pub id: String,
    pub index: usize,
    pub position: Vec3,
}

/// 只有文档身份需要适配。按下、松开和分帧投影全过程都核对同一份来源。
#[derive(PartialEq, Eq)]
pub enum SelectionSource {
    Scene {
        scene_id: SceneId,
        author_revision: u64,
        structure_revision: u64,
        terrain_revision: u64,
        derived_pose_revision: u64,
    },
    Model(ModelSelectionSource),
}

impl SelectionSource {
    pub fn host(&self) -> ViewportHost {
        match self {
            Self::Scene { .. } => ViewportHost::Scene,
            Self::Model(_) => ViewportHost::Asset,
        }
    }
}

pub struct SelectionGesture {
    pub source: SelectionSource,
    pub camera: MoveCamera,
    pub camera_entity: Entity,
    pub filter: SelectionFilter,
    pub start: Vec2,
    pub current: Vec2,
    pub additive: bool,
    pub dragging: bool,
}

pub struct SelectionScan {
    pub gesture: SelectionGesture,
    pub cursor: usize,
    pub members: Vec<SelectedMember>,
    pub rows: Vec<usize>,
}

impl SelectionGesture {
    pub fn matches(&self, source: &SelectionSource, frame: &ViewportPointerFrame, filter: SelectionFilter) -> bool {
        &self.source == source && self.filter == filter
            && self.camera_entity == frame.camera_entity && self.camera == frame.camera
    }
}
#[derive(Component)]
pub struct MultiSelectionRectangle;
#[derive(Component)]
pub struct MultiSelectionBadge;


#[derive(Resource, Default, PartialEq)]
pub struct SelectionPresentation {
    pub host: Option<ViewportHost>,
    pub region: Option<(Vec2,Vec2)>,
    pub count: usize,
    pub eligible: bool,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SelectionSample;

pub enum SelectionPoint<'a> {
    Placement(&'a str, Vec3),
    Row(Vec3),
    Retain,
}

impl SelectionScan {
    /// 场景摆放和独立模型树只提供本地身份与世界原点。两者逐帧使用按下时的相机判定，完整后才发布。
    pub fn advance<'a>(&mut self, range: std::ops::Range<usize>,
        mut point: impl FnMut(usize) -> Option<SelectionPoint<'a>>) -> Result<bool, String> {
        let min = self.gesture.start.min(self.gesture.current);
        let max = self.gesture.start.max(self.gesture.current);
        let start = self.cursor.max(range.start);
        let end = (start + CAPTURE_BUDGET).min(range.end);
        for index in start..end {
            let (position, id) = match point(index) {
                Some(SelectionPoint::Placement(id, position)) => (position, Some(id)),
                Some(SelectionPoint::Row(position)) => (position, None),
                Some(SelectionPoint::Retain) => { self.rows.push(index); continue; }
                None => continue,
            };
            if !self.gesture.camera.project(position).is_some_and(|p| p.cmpge(min).all() && p.cmple(max).all()) { continue; }
            if let Some(id) = id {
                if self.members.len() == MAX_SELECTED {
                    return Err(format!("框选超过{}个普通资产，请缩小范围；原选择已保留", MAX_SELECTED));
                }
                self.members.push(SelectedMember { id: id.to_owned(), index, position });
            } else { self.rows.push(index); }
        }
        self.cursor = end;
        Ok(end == range.end)
    }
}

/// 中央视口纯视觉选框，不参与鼠标命中。
#[derive(Component, Clone, Default)]
pub struct CourtyardSelectionRegion;
