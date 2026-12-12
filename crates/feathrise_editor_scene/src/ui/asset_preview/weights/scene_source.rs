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
    primitive: Option<usize>,
    expected_hash: Option<String>,
}

#[derive(Clone)]
pub(super) struct FrozenSceneSource {
    pub origin: SceneSource,
    pub hash: String,
}

/// 仅在场景真实联合保存后保留一份已提交来源，供后台核对最终版本并恢复权重设置。
pub(super) struct SavedSceneProof {
    pub staged: SourceGlbEdits,
    pub target: SourceGlbTarget,
}

impl SavedSceneProof {
    pub fn matches_target(&self, target: &SourceGlbTarget) -> bool {
        self.staged.scene_version(&self.target.path)
            .is_some_and(|version| version.confirms_saved_mesh(&self.target, target))
    }

    /// 同一保存事务的最终文件仍要逐项核对作者几何与权重；不能以哈希或节点个数替代。
    pub async fn verify(&self, target: &SourceGlbTarget, actual: &dyn WeightDocument,
        operations: WeightOperations, cancel: Arc<AtomicBool>) -> Result<(), String>
    {
        if !self.matches_target(target) { return Err("保存后的场景源节点或网格身份已变化".into()); }
        let version = self.staged.scene_version(&self.target.path).ok_or("保存前的场景来源已失效")?;
        let structure = Arc::new(version.open_staged_structure()?);
        let (node, mesh) = self.target.resolved_mesh(&structure, &self.staged)?;
        let address = target.node.as_ref().ok_or("保存后的场景缺少源节点")?;
        if node != address.index || Some(mesh) != address.mesh.map(|mesh| mesh as usize) {
            return Err("保存后的源节点未采用已确认的网格".into());
        }
        let staged = (operations.load_structure)(structure, address.scene, cancel.clone()).await?;
        staged.verify_source_geometry_and_weights(actual, &cancel)
    }
}

pub(super) struct SceneCommit {
    pub id: u64,
    pub source: SceneSource,
}

impl SceneSource {
    pub fn with_expected_hash(mut self, hash: String) -> Self {
        self.expected_hash = Some(hash);
        self
    }

    pub fn capture(root: PathBuf, object: SceneObjectTarget, expected_hash: String,
        editor: &SceneEditorState, session: &EditorAuthoringSession, browser: &EditorGltfBrowserState)
        -> Result<Self, String>
    {
        let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
        let source = resolve_source_target(&object, draft, false)?;
        let primitive = selected_primitive(&object, draft)?;
        let origin = Self { root, object, source, edits: draft.source_glb_edits.clone(), primitive, expected_hash: Some(expected_hash) };
        origin.current(editor, session, browser)?;
        Ok(origin)
    }

    /// 撤销或保存后重新冻结相同摆放与原网格地址，而不是把当前选中的骨骼误当成网格。
    pub fn rebind(&self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        browser: &EditorGltfBrowserState, saved: Option<&SavedSceneProof>) -> Result<Self, String>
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
        if !self.source.same_address(&source) && !saved.is_some_and(|saved|
            self.source.same_confirmed_address(&saved.target) && saved.matches_target(&source))
        {
            return Err("源模型或网格节点已变化，请重新选择".into());
        }
        if selected_primitive(&object, draft)? != self.primitive { return Err("源图元已变化，请重新选择".into()); }
        let next = Self { root: self.root.clone(), object, source, edits: draft.source_glb_edits.clone(),
            primitive: self.primitive, expected_hash: None };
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

    /// 初次读取还未接管工具，必须保留原网格选择；已有会话可在同一实例选骨。
    pub fn opening_selection_current(&self, browser: &EditorGltfBrowserState, selected_node: bool) -> bool {
        let SceneObjectKey::Placement { id, mesh, .. } = &self.object.key else { return false; };
        browser.selected_placement_id.as_ref() == Some(id)
            && (!selected_node || match mesh {
                Some(mesh) => browser.transform_source_node() == Some(mesh),
                None => browser.transform_placement_id() == Some(id.as_str()),
            })
    }

    pub fn authoring_current(&self, session: &EditorAuthoringSession,
        browser: &EditorGltfBrowserState) -> Result<(), String>
    {
        self.source_current(session)?;
        let SceneObjectKey::Placement { id, .. } = &self.object.key else { unreachable!("已核对摆放身份") };
        if browser.selected_placement_id.as_ref() != Some(id) { return Err("已切换到其他摆放".into()); }
        Ok(())
    }

    /// 松手或数值确认后，保留原实例的来源资格，不把切换侧栏或关闭请求当作取消。
    pub fn confirmed_current(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> Result<(), String> {
        if !editor.open || editor.scene_transition_in_progress
            || editor.selected_scene_id.as_ref() != Some(&self.object.scene_id)
        { return Err("场景已切换，权重草稿仍保留".into()); }
        self.source_current(session)
    }

    fn source_current(&self, session: &EditorAuthoringSession) -> Result<(), String> {
        if session.source_glb_busy || session.saving || session.revision != self.object.revision
            || self.object.hidden || self.object.locked
        { return Err("场景、源对象或编辑状态已变化".into()); }
        let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
        if draft.scene_id != self.object.scene_id { return Err("场景已切换".into()); }
        if selected_primitive(&self.object, draft)? != self.primitive {
            return Err("源图元已变化，权重草稿仍保留".into());
        }
        self.edits.verify_current(&draft.source_glb_edits)?;
        if !self.source.same_address(&resolve_source_target(&self.object, draft, false)?) {
            return Err("源 GLB 路径、节点或场景姿态已变化".into());
        }
        if self.edits.version(&self.source.path).is_some_and(|version| version.has_pending_node_poses()) {
            return Err("源节点姿态尚未与完整骨架同步".into());
        }
        Ok(())
    }

    /// 必须在后台执行：优先读取未保存草稿，同时核验磁盘和源内容哈希。
    pub async fn load(self, operations: WeightOperations, cancel: Arc<AtomicBool>)
        -> Result<(FrozenSceneSource, Arc<dyn WeightDocument>, (usize, usize, Option<usize>)), String>
    {
        let (bytes, hash, external) = source_glbs::freeze_source_async(&self.root, &self.edits, &self.source.path).await?;
        if self.expected_hash.as_deref().is_some_and(|expected| expected != hash) {
            return Err("读取时源 GLB 已变化，请重新选择".into());
        }
        let structure = Arc::new(external.open_structure(&bytes)?);
        let scene = self.source.node.as_ref().ok_or("场景权重缺少源节点")?.scene;
        // 与场景建模共用来源版本映射，不能用旧 mesh 编号或另一个节点代替。
        let (node, mesh) = self.source.resolved_mesh(&structure, &self.edits)?;
        let doc = (operations.load_structure)(structure, scene, cancel).await?;
        let primitive = self.primitive;
        Ok((FrozenSceneSource { origin: self, hash }, doc, (node, mesh, primitive)))
    }
}

fn selected_primitive(object: &SceneObjectTarget, draft: &crate::authoring::EditorSceneDraft) -> Result<Option<usize>, String> {
    let SceneObjectKey::Placement { index, id, mesh } = &object.key else { return Err("请选择场景网格".into()); };
    let record = draft.placements.placements.get(*index).filter(|record| &record.id == id).ok_or("场景实例已变化")?;
    if mesh.is_some() { return Ok(None); } // 外部 GLB 的节点下可继续切换图元。
    if record.asset_path != draft.placements_path() { return Err("请选择外部 GLB 的网格节点".into()); }
    match &record.asset_target {
        feathrise_scene_content::ScenePlacementAssetTarget::Primitive { primitive, .. } =>
            Ok(Some(usize::try_from(*primitive).map_err(|_| "源图元索引无效")?)),
        feathrise_scene_content::ScenePlacementAssetTarget::Mesh { .. } => Ok(None),
        _ => Err("所选主场景对象不是原生网格".into()),
    }
}

impl FrozenSceneSource {
    /// 编码完成后仍需主线程复核来源；只发原场景事务，不另存或自行写磁盘。
    pub fn request(&self, bytes: Arc<Vec<u8>>, editor: &SceneEditorState,
        session: &EditorAuthoringSession)
        -> Result<(SceneCommit, SourceGlbRequest), String>
    {
        self.origin.confirmed_current(editor, session)?;
        let id = SourceGlbReceipt::next_id();
        let request = SourceGlbRequest::ReplaceWeights { target: self.origin.object.clone(),
            source: self.origin.source.clone(), expected_hash: self.hash.clone(), bytes, receipt: id };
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
                    && session.undo.last().is_some_and(|command| history_matches(command, &self.source.edits, current, &self.source.source));
                if adopted { Ok(()) } else { Err("场景历史已变化，权重草稿仍保留".into()) }
            }
        })
    }
}

fn history_matches(command: &EditorCommand, expected: &SourceGlbEdits, current: Option<&SourceGlbEdits>, source: &SourceGlbTarget) -> bool {
    matches!(command, EditorCommand::SourceGlbsChanged { before, after, weight_origin: Some((path, scene, node)), .. }
        if source.path == *path && source.node.as_ref().is_some_and(|address| address.scene == *scene && address.index == *node)
            && before.verify_current(expected).is_ok() && current.is_some_and(|current| after.verify_current(current).is_ok()))
}

/// 沿场景现有双栈核对这次权重历史的方向，不能仅凭路径或修订数字继承选区。
pub(super) fn history_transition(command: &EditorCommand, previous: &SourceGlbEdits,
    current: &SourceGlbEdits, source: &SourceGlbTarget, undo: bool) -> bool {
    if undo { history_matches(command, current, Some(previous), source) }
    else { history_matches(command, previous, Some(current), source) }
}

/// 沿实际历史取目标草稿；撤销最后一笔时取上一版本冻结的磁盘原版，重读仍核验文件和外链。
pub(super) fn history_hash(source: &FrozenSceneSource, previous: &SourceGlbEdits, edits: &SourceGlbEdits) -> Option<String> {
    let path = &source.origin.source.path;
    edits.version(path).map(|version| version.content_hash.clone())
        .or_else(|| previous.version(path).map(|version| version.original_content_hash()))
        .or_else(|| source.origin.edits.verify_current(edits).is_ok().then(|| source.hash.clone()))
}

#[cfg(all(test, feature = "validation"))]
#[path = "scene_source/transaction_tests.rs"]
mod transaction_tests;

#[cfg(all(test, feature = "validation"))]
#[path = "scene_source/batch_tests.rs"]
mod batch_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Mat4;
    use crate::{authoring::source_glbs::SourceNodeAddress, ui::gltf_browser::EditorGltfMeshSelection};

    #[test]
    fn opening_requires_the_original_node_but_refresh_allows_selecting_a_joint() {
        let mesh = EditorGltfMeshSelection {
            placement_id: "actor".into(), node_path: vec!["Body".into()], mesh_name: "Body".into(),
            mesh_index: Some(1), node_index: Some(4), valid: true,
            orphaned_water_binding: false, empty_source_folder: false,
        };
        let source = SceneSource {
            root: PathBuf::from("assets"),
            object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId::parse("TEST").unwrap(), revision: 1,
                key: SceneObjectKey::Placement { index: 0, id: "actor".into(), mesh: Some(mesh.clone()) },
                name: "Body".into(), hidden: false, locked: false, copyable: false },
            source: SourceGlbTarget { path: "hero.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: SourceGlbEdits::default(), primitive: None, expected_hash: None,
        };
        let mut browser = EditorGltfBrowserState::default();
        browser.selected_placement_id = Some("actor".into());
        browser.selection = Some(mesh.clone());
        assert!(source.opening_selection_current(&browser, true));

        // 在同一实例切到骨骼：初次进入取消，已打开的调权会话可继续刷新。
        let joint = browser.selection.as_mut().unwrap();
        joint.node_index = Some(7);
        joint.mesh_index = None;
        joint.mesh_name.clear();
        assert!(!source.opening_selection_current(&browser, true));
        assert!(source.opening_selection_current(&browser, false));

        browser.selected_placement_id = Some("other".into());
        assert!(!source.opening_selection_current(&browser, true));
        assert!(!source.opening_selection_current(&browser, false));
        browser.selected_placement_id = Some("actor".into());
        browser.selection = Some(mesh.clone());
        browser.selection.as_mut().unwrap().orphaned_water_binding = true;
        assert!(!source.opening_selection_current(&browser, true));

        let mut main = source.clone();
        main.object.key = SceneObjectKey::Placement { index: 0, id: "actor".into(), mesh: None };
        browser.selection = None;
        assert!(main.opening_selection_current(&browser, true), "主场景直接摆放共用权重入口");
        browser.selection = Some(mesh);
        assert!(!main.opening_selection_current(&browser, true), "初次进入不能借其他源节点冒充摆放");
        assert!(main.opening_selection_current(&browser, false), "已有会话允许同实例切换选骨");
        browser.selected_placement_id = Some("other".into());
        assert!(!main.opening_selection_current(&browser, false), "不能跨实例继承旧目标");
    }

    #[test]
    fn source_identity_rejects_changed_nodes_and_world_transform() {
        let a = SourceGlbTarget { path: "hero.glb".into(), node: Some(SourceNodeAddress {
            scene: 0, index: 4, path: vec!["Body".into()].into(), mesh: Some(1), }), world: Mat4::IDENTITY };
        let mut b = a.clone();
        assert!(a.same_address(&b));
        b.node.as_mut().unwrap().index = 5;
        assert!(!a.same_address(&b));
        b = a.clone();
        b.node.as_mut().unwrap().scene = 1;
        assert!(!a.same_address(&b));
        b = a.clone();
        b.world = Mat4::from_translation(bevy::prelude::Vec3::X);
        assert!(!a.same_address(&b));
        b = a.clone();
        b.path = "other.glb".into();
        assert!(!a.same_address(&b));
    }

    #[test]
    fn main_scene_source_keeps_the_selected_primitive_and_placement() {
        let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let path = draft.placements_path();
        let record: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(serde_json::json!({
            "id": "native", "asset_path": path,
            "asset_target": {"kind": "primitive", "mesh": 4, "primitive": 1},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        })).unwrap();
        draft.placements.placements.push(record);
        let object = SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: 4,
            key: SceneObjectKey::Placement { index: 0, id: "native".into(), mesh: None },
            name: "native".into(), hidden: false, locked: false, copyable: false };
        assert_eq!(selected_primitive(&object, &draft).unwrap(), Some(1));
        let mut other = object.clone();
        if let SceneObjectKey::Placement { id, .. } = &mut other.key { *id = "other".into(); }
        assert!(selected_primitive(&other, &draft).is_err(), "不能跨摆放认领同号图元");
        draft.placements.placements[0].asset_path = "another.glb".into();
        assert!(selected_primitive(&object, &draft).is_err(), "外部 GLB 仍需明确选择源节点");
    }

    #[test]
    fn receipt_requires_exact_scene_history_before_and_after() {
        let before = SourceGlbEdits::default();
        let after = SourceGlbEdits::default();
        let other = SourceGlbEdits::default();
        let source = SourceGlbTarget { path: "hero.glb".into(), node: Some(SourceNodeAddress {
            scene: 0, index: 4, path: vec!["Body".into()].into(), mesh: Some(1), }), world: Mat4::IDENTITY };
        let command = EditorCommand::SourceGlbsChanged { before: before.clone(), after: after.clone(), bytes: 0, coupled: None,
            weight_origin: Some(("hero.glb".into(), 0, 4)) };
        assert!(history_matches(&command, &before, Some(&after), &source));
        assert!(!history_matches(&command, &other, Some(&after), &source));
        assert!(!history_matches(&command, &before, Some(&other), &source));
        assert!(!history_matches(&command, &before, None, &source));
        let mut other_node = source.clone();
        other_node.node.as_mut().unwrap().index = 5;
        assert!(!history_matches(&command, &before, Some(&after), &other_node));
        let other_command = EditorCommand::SourceGlbsChanged { before: before.clone(), after: after.clone(), bytes: 0, coupled: None,
            weight_origin: None };
        assert!(!history_matches(&other_command, &before, Some(&after), &source));
        assert!(history_transition(&command, &after, &before, &source, true));
        assert!(history_transition(&command, &before, &after, &source, false));
        assert!(!history_transition(&command, &before, &after, &source, true));
        assert!(!history_transition(&other_command, &after, &before, &source, true));
    }
}
