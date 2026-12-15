//! 多选集合与未完成的框选身份；完整结果一次发布，旧点击、切换场景和变换不能抢选。

use crate::authoring::EditorAuthoringSession;
use crate::ui::scene_objects::{SceneObjectState, effective_metadata};
use crate::ui::asset_preview::ModelSelectionSource;
use crate::viewport::{components::ViewportHost, modes::SelectionFilter};
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct SelectedMember {
    pub id: String,
    pub index: usize,
    pub position: Vec3,
}

/// 只有文档身份需要适配。按下、松开和分帧投影全过程都核对同一份来源。
#[derive(PartialEq, Eq)]
pub(super) enum SelectionSource {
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
    pub(super) fn host(&self) -> ViewportHost {
        match self {
            Self::Scene { .. } => ViewportHost::Scene,
            Self::Model(_) => ViewportHost::Asset,
        }
    }
}

pub(super) struct SelectionGesture {
    pub source: SelectionSource,
    pub camera: MoveCamera,
    pub camera_entity: Entity,
    pub filter: SelectionFilter,
    pub start: Vec2,
    pub current: Vec2,
    pub additive: bool,
    pub dragging: bool,
}

pub(super) struct SelectionScan {
    pub gesture: SelectionGesture,
    pub cursor: usize,
    pub members: Vec<SelectedMember>,
    pub rows: Vec<usize>,
}

pub(super) struct SelectionRefresh {
    pub revision: u64,
    pub structure: u64,
    pub terrain: u64,
    pub derived_pose: u64,
    pub cursor: usize,
    pub members: Vec<SelectedMember>,
}

#[derive(Resource, Default)]
pub(crate) struct PlacementSelectionSet {
    pub scene_id: Option<SceneId>,
    pub members: Arc<Vec<SelectedMember>>,
    pub revision: u64,
    pub author_revision: u64,
    pub structure_revision: u64,
    pub terrain_revision: u64, // 源局部记录未变时，所属地形的移动仍须局部刷新世界锚点。
    pub derived_pose_revision: u64,
    pub ready: bool,
    pub center: Vec3,
    // 树选择保留可管理的对象身份。整组几何操作只允许当前所有成员均可视口选取的选集。
    from_tree: bool,
    viewport_eligible: bool,
    pub(crate) terrain_patch_selected: bool,
    pub(super) gesture: Option<SelectionGesture>,
    pub(super) scan: Option<SelectionScan>,
    pub(super) refresh: Option<SelectionRefresh>,
    pub(super) owns_mouse: bool,
    pub(super) click: Option<SelectionGesture>,
}

impl PlacementSelectionSet {
    /// 松手只确认手势。用按下时的相机与坐标投射，避免边缘短点击因帧末悬停变化而丢失。
    pub(crate) fn click_ray(&self, host: ViewportHost, model: Option<ModelSelectionSource>) -> Option<(Ray3d, Vec2, bool)> {
        let click = self.click.as_ref()?;
        if click.source.host() != host { return None; }
        if let SelectionSource::Model(source) = click.source && Some(source) != model { return None; }
        Some((click.camera.ray(click.start)?, click.start, click.additive))
    }
    pub(crate) fn owns_mouse(&self) -> bool {
        self.owns_mouse
    }
    pub(crate) fn box_busy(&self) -> bool {
        self.gesture
            .as_ref()
            .is_some_and(|gesture| gesture.dragging)
            || self.scan.is_some()
    }
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.members.iter().any(|member| member.id == id)
    }
    pub(crate) fn ready_for(&self, session: &EditorAuthoringSession) -> bool {
        self.ready
            && self.author_revision == session.revision
            && self.structure_revision == session.placement_structure_revision
            && self.terrain_revision == session.terrain_revision
            && self.derived_pose_revision == session.placement_derived_pose_revision
            && session
                .draft
                .as_ref()
                .is_some_and(|draft| self.scene_id.as_ref() == Some(&draft.scene_id))
    }

    pub(crate) fn is_tree_selection(&self) -> bool {
        self.from_tree
    }

    pub(super) fn viewport_eligible(&self) -> bool {
        self.viewport_eligible
    }

    pub(crate) fn ready_for_viewport(&self, session: &EditorAuthoringSession) -> bool {
        self.viewport_eligible && self.ready_for(session)
    }

    pub(super) fn viewport_members(&self, session: &EditorAuthoringSession, objects: Option<&SceneObjectState>) -> Vec<SelectedMember> {
        let mut members = self.members.as_ref().clone();
        if !self.viewport_eligible {
            // 从场景树切回视口追加时，保留可拾取成员，隐藏与锁定成员只在树中管理。
            members.retain(|member| member_record(session, member)
                .is_some_and(|record| effective_metadata(objects, session, record).selectable()));
        }
        members
    }

    pub(crate) fn clear(&mut self) {
        if !self.members.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
        self.members = Arc::default();
        self.terrain_patch_selected = false;
        self.ready = false;
        self.from_tree = false;
        self.viewport_eligible = false;
        self.refresh = None;
    }

    pub(crate) fn publish(
        &mut self,
        members: Vec<SelectedMember>,
        session: &EditorAuthoringSession,
    ) {
        self.from_tree = false;
        self.republish(members, session, None);
    }

    pub(crate) fn publish_from_tree(
        &mut self,
        members: Vec<SelectedMember>,
        session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>,
    ) {
        self.from_tree = true;
        self.republish(members, session, objects);
    }

    pub(crate) fn republish(
        &mut self,
        members: Vec<SelectedMember>,
        session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>,
    ) {
        self.scene_id = session.draft.as_ref().map(|draft| draft.scene_id.clone());
        self.center = selection_center(&members);
        // 源局部地形记录仍只保存 Y 轴旋转；发布选集时记录约束，绘制与拾取每帧直接读取。
        self.terrain_patch_selected = false;
        self.viewport_eligible = !members.is_empty();
        for member in &members {
            let record = member_record(session, member);
            self.terrain_patch_selected |= record.is_some_and(|record| record.terrain_patch.is_some());
            // 批量元数据先整体发布、再分帧写回；使用当前生效值认证视口操作。
            self.viewport_eligible &= record.is_some_and(|record| effective_metadata(objects, session, record).selectable());
        }
        self.members = Arc::new(members);
        self.author_revision = session.revision;
        self.structure_revision = session.placement_structure_revision;
        self.terrain_revision = session.terrain_revision;
        self.derived_pose_revision = session.placement_derived_pose_revision;
        self.revision = self.revision.wrapping_add(1);
        self.ready = true;
        self.refresh = None;
    }

    pub(crate) fn click(
        &mut self,
        member: SelectedMember,
        additive: bool,
        session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>,
    ) -> Result<(), String> {
        self.click_member(member, additive, session, objects, false)
    }

    pub(crate) fn click_from_tree(
        &mut self,
        member: SelectedMember,
        additive: bool,
        session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>,
    ) -> Result<(), String> {
        self.click_member(member, additive, session, objects, true)
    }

    /// 只增减完整普通实例；复制的是有上限的短 ID，不复制作者记录、水绑定或场景。
    fn click_member(
        &mut self,
        member: SelectedMember,
        additive: bool,
        session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>,
        from_tree: bool,
    ) -> Result<(), String> {
        let record = member_record(session, &member).ok_or("选中的完整对象已变化")?;
        if crate::authoring::placement_pose::is_automatic_volume(record) {
            return Err("自动三维雕刻层请使用专用作者入口".into());
        } // 单击与Shift追加同样不能把专用拓扑层收编为普通选集；拒绝时原选集保持不变。
        if !from_tree && !effective_metadata(objects, session, record).selectable() {
            return Err("隐藏或锁定的对象可在场景树中管理".into());
        }
        let append = additive
            && !self.members.is_empty()
            && session.draft.as_ref().is_some_and(|draft| self.scene_id.as_ref() == Some(&draft.scene_id));
        if append && !self.ready_for(session) {
            return Err("多选对象位置正在更新，请稍后再追加选择".into()); // 先完成原有有界复核，不能给旧世界锚点盖上新源修订。
        }
        let mut members = if !append {
            Vec::new()
        } else if from_tree {
            self.members.as_ref().clone()
        } else {
            self.viewport_members(session, objects)
        };
        if let Some(index) = members.iter().position(|old| old.id == member.id) {
            members.remove(index);
        } else {
            if members.len() == super::MAX_SELECTED {
                return Err(format!(
                    "多选最多{}个普通资产，请缩小选择范围",
                    super::MAX_SELECTED
                ));
            }
            members.push(member);
        }
        self.from_tree = from_tree;
        self.republish(members, session, objects);
        Ok(())
    }
}

fn member_record<'a>(session: &'a EditorAuthoringSession, member: &SelectedMember) -> Option<&'a ScenePlacementRecord> {
    session.draft.as_ref()?.placements.placements.get(member.index)
        .filter(|record| record.id == member.id)
}

fn selection_center(members: &[SelectedMember]) -> Vec3 {
    if members.is_empty() {
        return Vec3::ZERO;
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for member in members {
        min = min.min(member.position);
        max = max.max(member.position);
    }
    (min + max) * 0.5
}
