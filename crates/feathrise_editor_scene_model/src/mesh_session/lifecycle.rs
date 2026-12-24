//! 只有当前工作网格拥有输入。换代保留已确认选区，退出时原子清理工具和在途候选。
use super::{MeshEditState, input::PreviewWorld, selection::{MeshSelection, SelectionTransfer}, types::EditTarget};
use bevy::prelude::default;

impl MeshEditState {
    pub fn close(&mut self, world: &mut PreviewWorld) {
        world.restore(self);
        self.surface = default();
        self.scene_document = None;
        self.inspection = None;
        self.sculpt = default();
        self.sculpt_pending = None;
        self.precision = default();
        self.snap_target = None;
        self.symmetry_x = false; // 对称只属于当前建模会话，不传播给下一个对象或标签。
        self.proportional = default();
        self.retire_mesh(world);
        self.target = None;
        self.jobs.cancel();
        self.pivot = None;
        self.pending_selection = None;
        if let Some(movement) = self.movement.take() { world.retire(movement); }
        self.waiting_pick = None;
        self.box_selection = None;
        self.hover = None;
        self.handle_hover = None;
        self.selected = MeshSelection::default();
        self.release_capture = true; // 返回对象模式的这次鼠标释放仍属于元素编辑。
    }

    /// 只有已采用的网格才能替换选区依据。重读尚未完成就再次换代时，仍从同一份原网格映射。
    pub fn detach_mesh(&mut self) {
        if let Some(mesh) = self.world_mesh.take() {
            self.reload_selection = Some(SelectionTransfer::Reload(mesh, self.kind, self.selected.clone()));
        }
        self.scene_document = None;
        self.inspection = None;
        self.pivot = None;
    }

    pub fn retire_overlay(&mut self, world: &mut PreviewWorld) {
        if let Some(overlay) = self.confirmed_overlay.take() { world.retire(overlay); }
    }

    /// 选区快照可能持有旧网格的最后一份邻接表。重读成功或退出时都交给作者后台统一释放。
    pub fn retire_mesh(&mut self, world: &mut PreviewWorld) {
        self.retire_overlay(world);
        let pending = match &mut self.target {
            Some(EditTarget::Native(target)) => target.pending_commit.take(),
            _ => None,
        };
        if self.world_mesh.is_some() || self.reload_selection.is_some() || pending.is_some() {
            let old = (self.world_mesh.take(), self.reload_selection.take(), pending);
            world.retire(old);
        }
    }

    pub fn cancel_surface_input(&mut self) {
        self.cancel_uv_drag();
        self.surface.view.cancel_pick();
        self.surface.paint.cancel();
    }
}
