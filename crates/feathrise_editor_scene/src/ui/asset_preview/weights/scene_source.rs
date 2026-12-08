//! 场景引用 GLB 的调权来源适配：冻结完整草稿，并交由场景已有的源文件历史提交。

use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, source_glbs::{self, SourceGlbEdits, SourceGlbTarget}},
    resources::SceneEditorState,
    ui::{
        gltf_browser::EditorGltfBrowserState,
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
        scene_source_glb::{SourceGlbReceipt, SourceGlbRequest, resolve_source_target},
    },
};
use feathrise_editor_glb_model::weights::{WeightDocument, WeightOperations};
use std::{path::PathBuf, sync::{Arc, atomic::AtomicBool}};

/// 原网格身份在进入时冻结；选择骨骼只改变同一摆放的树选择，不改变提交目标。
#[derive(Clone)]
pub(super) struct SceneSource {
    pub root: PathBuf,
    pub object: SceneObjectTarget,
    pub source: SourceGlbTarget,
    pub edits: SourceGlbEdits,
    expected_hash: Option<String>,
}

#[derive(Clone)]
pub(super) struct FrozenSceneSource {
    pub origin: SceneSource,
    pub hash: String,
}

pub(super) struct SceneCommit {
    pub id: u64,
    pub source: SceneSource,
}

impl SceneSource {
    pub fn capture(root: PathBuf, object: SceneObjectTarget, expected_hash: String,
        editor: &SceneEditorState, session: &EditorAuthoringSession, browser: &EditorGltfBrowserState)
        -> Result<Self, String>
    {
        let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
        let source = resolve_source_target(&object, draft, false)?;
        let origin = Self { root, object, source, edits: draft.source_glb_edits.clone(), expected_hash: Some(expected_hash) };
        origin.current(editor, session, browser)?;
        Ok(origin)
    }

    /// 撤销或保存后重新冻结相同摆放与原网格地址，而不是把当前选中的骨骼误当成网格。
    pub fn rebind(&self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        browser: &EditorGltfBrowserState) -> Result<Self, String>
    {
        let mut object = self.object.clone();
        object.revision = session.revision;
        let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
        let SceneObjectKey::Placement { index, id, .. } = &object.key else { return Err("源摆放已变化".into()) };
        let record = draft.placements.placements.get(*index).filter(|record| &record.id == id)
            .ok_or("源摆放已变化")?;
        object.hidden = record.editor.hidden;
        object.locked = record.editor.locked;
        let source = resolve_source_target(&object, draft, false)?;
        if !same_source(&self.source, &source) {
            return Err("源模型或网格节点已变化，请重新选择".into());
        }
        let next = Self { root: self.root.clone(), object, source, edits: draft.source_glb_edits.clone(), expected_hash: None };
        next.current(editor, session, browser)?;
        Ok(next)
    }

    /// 每次后台结果采用前重核场景修订、实例、源地址及草稿 Arc。
    pub fn current(&self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        browser: &EditorGltfBrowserState) -> Result<(), String>
    {
        if !self.object.current(editor, session) {
            return Err("场景、源对象或编辑状态已变化".into());
        }
        self.authoring_current(session, browser)
    }

    pub fn authoring_current(&self, session: &EditorAuthoringSession,
        browser: &EditorGltfBrowserState) -> Result<(), String>
    {
        if session.source_glb_busy || session.saving || session.revision != self.object.revision
            || self.object.hidden || self.object.locked
        { return Err("场景、源对象或编辑状态已变化".into()); }
        let SceneObjectKey::Placement { id, mesh: Some(_), .. } = &self.object.key else {
            return Err("请选择外部 GLB 的网格节点".into());
        };
        if browser.selected_placement_id.as_ref() != Some(id) { return Err("已切换到其他摆放".into()); }
        let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
        if draft.scene_id != self.object.scene_id { return Err("场景已切换".into()); }
        self.edits.verify_current(&draft.source_glb_edits)?;
        if !same_source(&self.source, &resolve_source_target(&self.object, draft, false)?) {
            return Err("源 GLB 路径、节点或场景姿态已变化".into());
        }
        if self.edits.version(&self.source.path).is_some_and(|version| version.has_pending_node_poses()) {
            return Err("源节点姿态尚未与完整骨架同步".into());
        }
        Ok(())
    }

    /// 必须在后台执行：优先读取未保存草稿，同时核验磁盘和源内容哈希。
    pub async fn load(self, operations: WeightOperations, cancel: Arc<AtomicBool>)
        -> Result<(FrozenSceneSource, Arc<dyn WeightDocument>), String>
    {
        let (bytes, hash) = source_glbs::freeze_bytes_async(&self.root, &self.edits, &self.source.path).await?;
        if self.expected_hash.as_deref().is_some_and(|expected| expected != hash) {
            return Err("读取时源 GLB 已变化，请重新选择".into());
        }
        let doc = (operations.load_bytes)(bytes.clone(), cancel).await?;
        Ok((FrozenSceneSource { origin: self, hash }, doc))
    }
}

impl FrozenSceneSource {
    /// 编码完成后仍需主线程复核来源；只发原场景事务，不另存或自行写磁盘。
    pub fn request(&self, bytes: Arc<Vec<u8>>, editor: &SceneEditorState,
        session: &EditorAuthoringSession, browser: &EditorGltfBrowserState)
        -> Result<(SceneCommit, SourceGlbRequest), String>
    {
        self.origin.current(editor, session, browser)?;
        let id = SourceGlbReceipt::next_id();
        let request = SourceGlbRequest::ReplaceBytes { target: self.origin.object.clone(),
            expected_hash: self.hash.clone(), bytes, receipt: id };
        Ok((SceneCommit { id, source: self.origin.clone() }, request))
    }
}

impl SceneCommit {
    /// 只有本请求成功且场景历史仍持有其完整 before/after，才能收起局部笔画草稿。
    pub fn receipt(&self, receipt: &SourceGlbReceipt, session: &EditorAuthoringSession)
        -> Option<Result<(), String>>
    {
        if receipt.id != self.id { return None; }
        Some(match &receipt.result {
            Err(error) => Err(error.clone()),
            Ok(false) => Err("源 GLB 没有采用权重变化，草稿仍保留".into()),
            Ok(true) => {
                let current = session.draft.as_ref().filter(|draft| draft.scene_id == self.source.object.scene_id)
                    .map(|draft| &draft.source_glb_edits);
                let adopted = session.revision == self.source.object.revision.wrapping_add(1)
                    && session.undo.last().is_some_and(|command| history_matches(command, &self.source.edits, current));
                if adopted { Ok(()) } else { Err("场景历史已变化，权重草稿仍保留".into()) }
            }
        })
    }
}

fn history_matches(command: &EditorCommand, expected: &SourceGlbEdits, current: Option<&SourceGlbEdits>) -> bool {
    matches!(command, EditorCommand::SourceGlbsChanged { before, after, .. }
        if before.verify_current(expected).is_ok() && current.is_some_and(|current| after.verify_current(current).is_ok()))
}

fn same_source(a: &SourceGlbTarget, b: &SourceGlbTarget) -> bool {
    a.path == b.path && a.world == b.world && match (&a.node, &b.node) {
        (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index && a.path == b.path && a.mesh == b.mesh,
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Mat4;
    use crate::authoring::source_glbs::SourceNodeAddress;

    #[test]
    fn source_identity_rejects_changed_nodes_and_world_transform() {
        let a = SourceGlbTarget { path: "hero.glb".into(), node: Some(SourceNodeAddress {
            scene: 0, index: 4, path: vec!["Body".into()].into(), mesh: Some(1), }), world: Mat4::IDENTITY };
        let mut b = a.clone();
        assert!(same_source(&a, &b));
        b.node.as_mut().unwrap().index = 5;
        assert!(!same_source(&a, &b));
        b = a.clone();
        b.node.as_mut().unwrap().scene = 1;
        assert!(!same_source(&a, &b));
        b = a.clone();
        b.world = Mat4::from_translation(bevy::prelude::Vec3::X);
        assert!(!same_source(&a, &b));
        b = a.clone();
        b.path = "other.glb".into();
        assert!(!same_source(&a, &b));
    }

    #[test]
    fn receipt_requires_exact_scene_history_before_and_after() {
        let before = SourceGlbEdits::default();
        let after = SourceGlbEdits::default();
        let other = SourceGlbEdits::default();
        let command = EditorCommand::SourceGlbsChanged { before: before.clone(), after: after.clone(), bytes: 0 };
        assert!(history_matches(&command, &before, Some(&after)));
        assert!(!history_matches(&command, &other, Some(&after)));
        assert!(!history_matches(&command, &before, Some(&other)));
        assert!(!history_matches(&command, &before, None));
    }
}
