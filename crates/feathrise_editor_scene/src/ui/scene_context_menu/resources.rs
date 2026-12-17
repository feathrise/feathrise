//! 单个临时菜单与至多一个明确操作；不持有整图或另建保存状态。

use super::{
    components::SubmenuItem,
    types::{FillVegetationPreset, MenuArgument, MenuTarget, SceneMenuAction, SceneObjectKey,
        SceneObjectRequest, SceneObjectTarget, TreeClickTarget},
};
use crate::ui::asset_preview::gltf_tree::TreeItemBinding;
use bevy::prelude::*;

#[derive(Resource, Default)]
pub struct SceneContextMenuState {
    pub(super) target: Option<MenuTarget>,
    pub(super) anchor: Vec2,
    pub(super) renaming: bool,
    pub(super) submenu: Option<SceneMenuAction>,
    pub(super) reset_scroll: bool,
    pub(super) name_action: Option<SceneMenuAction>,
    pub(super) captured_this_frame: bool,
    /// 关闭点击先等待原鼠标静默门，随后只发布一帧，不能在其他场景补执行。
    pub(super) queued: Option<(MenuTarget, SceneMenuAction, MenuArgument)>,
    pub(super) last_tree_click: Option<(TreeClickTarget, f64)>,
    pub(super) tree_focus_queued: bool,
    pub(crate) ready: Option<SceneObjectRequest>,
    pub(crate) vegetation_fill_ready: Option<(SceneObjectTarget, FillVegetationPreset)>,
    /// 独立 GLB 与主场景共用菜单派发时机；文件作者在同一输入帧消费已核对的目标。
    pub(crate) asset_ready: Option<(TreeItemBinding, SceneMenuAction)>,
    pub(super) asset_focus_ready: Option<(u64, usize)>,
    pub(super) batch_ready: Option<(super::batch::BatchTarget, SceneMenuAction, String)>,
    pub(crate) asset_batch_ready: Option<((u64, usize), std::sync::Arc<Vec<usize>>, SceneMenuAction)>,
}

/// 实际外部作者只收到自己那一行的已校验命令，不依赖普通场景各类完整对象格式。
pub struct DomainSceneRequest<'a> {
    pub kind: crate::game_authoring::scene_interaction::DomainItemKind,
    pub id: &'a str,
    pub action: super::types::SceneMenuAction,
    pub name: &'a str,
    pub hidden: bool,
    pub locked: bool,
}

impl SceneContextMenuState {
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn frozen_row(&self) -> Option<(Entity, &SceneObjectTarget)> {
        self.target.as_ref()?.source().map(|source| (source.row, &source.object))
    }

    pub(super) fn shows_action(
        &self, target: &MenuTarget, action: SceneMenuAction,
        session: &crate::authoring::EditorAuthoringSession, item: Option<&SubmenuItem>,
    ) -> bool {
        match item {
            None => target.shows(action, session, false),
            Some(SubmenuItem::GlbCreation) => self.submenu == Some(SceneMenuAction::NewGlbContent)
                && target.shows(action, session, true),
            Some(SubmenuItem::VegetationPreset(_)) => self.submenu == Some(SceneMenuAction::FillVegetation)
                && target.shows(action, session, false),
        }
    }

    pub(super) fn set_submenu(&mut self, action: Option<SceneMenuAction>) {
        if self.submenu != action {
            self.submenu = action;
        }
    }

    pub(crate) fn rebind_loaded_vegetation(&mut self, target: &SceneObjectTarget, revision: u64) {
        let SceneObjectKey::Vegetation { index, terrain, id, output, cold: None } = &target.key else { return; };
        let pending = |previous: &SceneObjectTarget| {
            previous.revision == revision && previous.scene_id == target.scene_id
                && matches!(&previous.key, SceneObjectKey::Vegetation {
                    index: old_index, terrain: old_terrain, id: old_id, output: old_output, cold: Some(_),
                } if (old_index, old_terrain, old_id, old_output) == (index, terrain, id, output))
        };
        if let Some((TreeClickTarget::Scene(first), _)) = self.last_tree_click.as_mut() && pending(&first.object) {
            first.object = target.clone();
        }
        // 画布若恰在第二次释放和静默门之间完成，只续接同一行的聚焦，不解冻其他命令。
        if let Some((MenuTarget::Author { source, .. }, SceneMenuAction::Focus, _)) = self.queued.as_mut()
            && self.tree_focus_queued && pending(&source.object)
        {
            source.object = target.clone();
        }
    }

    pub fn domain_request(&self, editor: &crate::resources::SceneEditorState, session: &crate::authoring::EditorAuthoringSession) -> Option<DomainSceneRequest<'_>> {
        let request = self.ready.as_ref().filter(|request| request.target.current(editor, session) && request.target.allows(request.action))?;
        let super::types::SceneObjectKey::Domain { kind, id, .. } = &request.target.key else { return None; };
        Some(DomainSceneRequest { kind: *kind, id, action: request.action, name: &request.name, hidden: request.target.hidden, locked: request.target.locked })
    }
    pub fn owns_mouse(&self) -> bool {
        self.target.is_some() || self.captured_this_frame
    }

    /// 后台采用若推进作者修订，须等菜单编辑与已冻结的点击分派完成。
    pub(crate) fn has_pending_interaction(&self) -> bool {
        self.owns_mouse() || self.queued.is_some() || self.ready.is_some() || self.vegetation_fill_ready.is_some() || self.asset_ready.is_some()
            || self.asset_focus_ready.is_some() || self.batch_ready.is_some() || self.asset_batch_ready.is_some()
    }
}
