//! 水体目录身份校验，内存画布和历史走共用引用预检。

use super::*;
use crate::ui::{
    preset_reference_check::{CHECKS_PER_FRAME, PresetReferenceCheck, ReferenceKind},
    scene_documents::SceneDocuments,
};

pub(in super::super) struct WaterDeletePreflight {
    check: PresetReferenceCheck,
    catalog_revision: u64,
}

impl WaterDeletePreflight {
    pub(in super::super) fn new(session: &EditorAuthoringSession, registry: &WaterPresetRegistry, id: String) -> Self {
        Self {
            check: PresetReferenceCheck::new(session, ReferenceKind::Water, id),
            catalog_revision: registry.revision,
        }
    }

    fn advance(&mut self, session: &EditorAuthoringSession, registry: &WaterPresetRegistry, documents: Option<&SceneDocuments>, budget: usize) -> Result<bool, String> {
        if registry.revision != self.catalog_revision || registry.last_error.is_some()
            || registry.resolve(&self.check.id).is_none()
        {
            return Err("删除检查期间场景或预设目录已变化；未写入文件，请重新确认删除".into());
        }
        // 规范 ID 和历史别名使用与运行时相同的解析器；空旧值是内联水材质，不引用目录。
        self.check.advance(session, documents, budget, |preset, target| {
            registry.resolve(preset).is_some_and(|resolved| resolved.id == target)
        })
    }
}

pub(in super::super) fn advance_delete_preflight(
    ops: Res<WaterOperations>,
    mut state: ResMut<WaterPresetEditorState>,
    registry: Option<Res<WaterPresetRegistry>>,
    mut session: ResMut<EditorAuthoringSession>,
    documents: Option<Res<SceneDocuments>>,
    mut editor: ResMut<SceneEditorState>,
) {
    let Some(mut pending) = state.delete_preflight.take() else { return; };
    if !editor.open || editor.close_requested {
        session.water_preset_delete_pending = false;
        state.status = "已取消尚未写入的水体预设删除检查".into();
        return;
    }
    let result = registry.as_deref().ok_or_else(|| "水体目录已失效，未删除任何文件".to_owned())
        .and_then(|registry| pending.advance(&session, registry, documents.as_deref(), CHECKS_PER_FRAME));
    match result {
        Ok(false) => state.delete_preflight = Some(pending),
        Err(error) => { session.water_preset_delete_pending = false; editor.status = error.clone(); state.status = error; }
        Ok(true) => {
            let registry = registry.as_deref().expect("完成检查需要有效目录");
            let baseline = baseline_catalog(registry);
            let baseline_revision = pending.catalog_revision;
            let mutation = WaterCatalogMutation::Delete { id: pending.check.id };
            let root = workspace_asset_root();
            state.status = "正在后台扫描全部场景水域引用；确认无引用后才会删除…".into();
            let write_catalog_transaction = ops.write_catalog;
            state.write_task = Some(IoTaskPool::get().spawn(async move {
                write_catalog_transaction(root, baseline, mutation, baseline_revision, None)
            }));
        }
    }
}

#[cfg(test)]
mod tests;
