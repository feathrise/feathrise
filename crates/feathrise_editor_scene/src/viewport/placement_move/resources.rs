//! 一次移动拖动与三键和弦的独占状态，所有者在静默帧才归还鼠标。

use super::types::{MoveDrag, MoveHandle, PendingBuildingMove};
use bevy::prelude::*;

#[derive(Resource, Default)]
pub(crate) struct PlacementMoveState {
    pub(super) group: Option<super::group_types::GroupDrag>,
    pub(super) group_task: Option<bevy::tasks::Task<Result<super::group_types::PreparedGroupMove, String>>>,
    pub(super) drag: Option<MoveDrag>,
    pub(super) pending_building: Option<PendingBuildingMove>, // 最多保留本次单槽校验的一个模型预览。
    pub(super) hover: Option<MoveHandle>,
    pub(super) owns_mouse: bool,
    pub(super) source_drag: Option<super::source_node::SourceNodeDrag>,
    pub(super) source_pending: Option<super::source_node::SourceNodeDrag>,
    pub(super) source_display: Option<super::source_node::SourceNodeDisplay>,
    pub(super) wall: super::wall::WallMoveState,
}

impl PlacementMoveState {
    #[cfg(feature = "validation")]
    pub(crate) fn active_or_hovered_handle(&self) -> Option<MoveHandle> {
        self.drag.as_ref().map(|drag| drag.handle).or(self.wall.active_handle()).or(self.hover)
    }

    /// 右栏仅借用本笔光学属性预览；已保存记录与历史在释放前不变。
    pub(crate) fn light_preview(&self, scene: &feathrise_scene_content::SceneId, id: &str) -> Option<&feathrise_scene_content::ScenePlacementRecord> {
        self.drag.as_ref().filter(|drag| matches!(drag.handle, MoveHandle::Light(_)) && drag.valid
            && &drag.scene_id == scene && drag.before.id == id).map(|drag| &drag.preview)
    }
    /// 常驻游戏只读原手势已经采用的值；不暴露可变事务，也不另行计算鼠标或写历史。
    pub(crate) fn embedded_single(&self) -> Option<(&feathrise_scene_content::SceneId, usize, u64, u64,
        &feathrise_scene_content::ScenePlacementRecord, Mat4)> {
        let drag = self.drag.as_ref().or_else(|| self.pending_building.as_ref().map(|pending| &pending.drag))?;
        if drag.animation.is_some() || matches!(drag.handle, MoveHandle::Light(_)) { return None; } // 时间轴姿势与光学参数均不接管工程进程的摆放矩阵。
        Some((&drag.scene_id, drag.record_index, drag.author_revision, drag.structure_revision, &drag.before, drag.applied_world))
    }

    pub(crate) fn animation_pose(
        &self, scene: &feathrise_scene_content::SceneId, id: &str,
    ) -> Option<crate::ui::scene_motion::SceneAnimationFramePose> {
        let drag = self.drag.as_ref().filter(|drag| &drag.scene_id == scene && drag.before.id == id)?;
        drag.animation.as_ref().map(|animation| animation.pose)
    }

    pub(crate) fn embedded_group(&self) -> Option<(&feathrise_scene_content::SceneId, u64, u64, u64,
        &std::sync::Arc<Vec<crate::viewport::multi_select::SelectedMember>>, Mat4, bool, bool)> {
        let group = self.group.as_ref()?;
        let matrix = group.delta_transform().to_matrix();
        Some((&group.scene_id, group.author_revision, group.structure_revision, group.selection_revision,
            &group.members, matrix, group.phase == super::group_types::GroupPhase::Finishing, group.committed))
    }

    pub(crate) fn exit_pending(&self) -> bool {
        self.group.is_some() || self.group_task.is_some() || self.drag.is_some() || self.pending_building.is_some()
            || self.source_drag.is_some() || self.source_pending.is_some() || self.wall.dragging()
    }

    pub(crate) fn grid_reference(&self, control: bool) -> Option<(Vec3, Vec3, feathrise_editor_core::EditorTranslationSnap)> {
        if let Some(group) = &self.group { return Some((group.origin, group.origin + group.delta, group.snapping.translation_snap(control, group.origin.to_array()))); }
        if let Some(grid) = self.wall.grid_reference(control) { return Some(grid); }
        let drag = self.drag.as_ref().or_else(|| self.pending_building.as_ref().map(|pending| &pending.drag))?;
        (!matches!(drag.handle, MoveHandle::Light(_))).then(|| (drag.world_origin, drag.preview_world_position(), drag.translation_snap()))
    }
    pub(crate) fn boundary_preview(&self, index: usize, path: &feathrise_scene_content::SceneBoundaryPath,
        revision: u64) -> Option<crate::authoring::boundary::BoundaryPose> {
        self.wall.preview(index, path, revision)
    }

    pub(crate) fn multi_transform_active(&self) -> bool { self.group.is_some() }
    pub(crate) fn group_delta(&self) -> Vec3 { self.group.as_ref().map_or(Vec3::ZERO, |group| group.delta) }
    pub(crate) fn group_position(&self, position: Vec3) -> Vec3 {
        self.group.as_ref().map_or(position, |group| group.transformed_position(position))
    }
    pub(crate) fn owns_mouse(&self) -> bool {
        self.owns_mouse
    }

    pub(crate) fn owns_source_node(&self, entity: Entity) -> bool {
        self.source_drag.as_ref().or(self.source_pending.as_ref()).is_some_and(|drag| drag.entity() == entity)
    }

    /// 静水Y轴沿用移动工具的统一捕获门，最终release与和弦仍由同一静默帧归还。
    pub(crate) fn capture_mouse(&mut self) {
        self.owns_mouse = true;
    }

    pub(super) fn release_when_quiet(&mut self, mouse: &ButtonInput<MouseButton>) {
        if self.drag.is_none() && self.group.is_none() && self.source_drag.is_none() && !self.wall.dragging()
            && !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
            && ![MouseButton::Left, MouseButton::Right, MouseButton::Middle]
                .into_iter()
                .any(|key| mouse.just_released(key))
        {
            self.owns_mouse = false;
        } // Esc、主键松开及和弦后续释放都不能让世界补收到旧手势。
    }
}
