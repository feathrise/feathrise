//! 对象操作只冻结 B 的身份。切换编辑目标后，从 A 的当前文档取两份网格，绝不拼接旧预览。
use super::{MeshEditState, MeshElementKind, jobs::CommitGuard, native_source::{NativeOrigin, apply_topology},
    selection::SelectionTransfer};
use crate::{authoring::{EditorAuthoringSession, source_glbs::surface::MainMeshChange}, ui::asset_preview::DocumentState};
use bevy::math::Mat4;
use feathrise_editor_animation_model::{data::{AnimationDocument, GlbStructure}, resources::MeshCommitKind};
use feathrise_editor_mesh_model::{TopologyOperations, source::read_native_mesh_geometry, tools::{BooleanOperation, ObjectAction}};
use feathrise_editor_scene_model::{source_glbs::SourceGlbIdentity, tree::TreeItemBinding};
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::{Arc, Weak, atomic::AtomicBool};

pub(super) const MARKED_B: &str = "已标记 B，按 Tab 返回对象模式，再进入同一文档中的网格 A";

enum Owner {
    File { binding: TreeItemBinding, document: Weak<AnimationDocument> },
    Scene { edits: SourceGlbIdentity, revision: u64, index: usize, id: String, hash: String, main: bool },
}

pub(super) struct Operand {
    owner: Owner,
    path: std::path::PathBuf,
    node: usize,
    world: Mat4,
    name: String,
}

impl Operand {
    fn mark(state: &MeshEditState) -> Result<Self, String> {
        let source = state.surface_source().ok_or("网格来源尚未就绪")?;
        let document = state.surface_document().ok_or("网格文档尚未就绪")?;
        let (owner, name) = match &source.origin {
            NativeOrigin::Boundary(_) => return Err("空气墙不能参与网格组合".into()),
            NativeOrigin::Asset { binding, document, .. } => (
                Owner::File { binding: binding.clone(), document: Arc::downgrade(document) }, format!("#{}", source.node)),
            NativeOrigin::Scene { object, edits, hash, .. } => {
                let scene = state.scene_document.as_ref().ok_or("场景文档尚未就绪")?;
                let input = &scene.input;
                let main = input.main_scene();
                let name = if main { object.name.clone() } else { format!("#{}", source.node) };
                (Owner::Scene { edits: edits.identity(), revision: object.revision, index: input.index,
                    id: input.record.id.clone(), hash: hash.clone(), main }, name)
            }
        };
        Ok(Self { owner, path: document.source_path().to_owned(), node: source.node, world: source.world, name })
    }

    /// 主场景可能为两个尚未保存的摆放各自物化出相同的临时节点号。只能按稳定 ID 找回 B。
    fn compatible(&self, state: &MeshEditState) -> bool {
        let Some(source) = state.surface_source() else { return false; };
        if state.surface_document().is_none_or(|doc| doc.source_path() != self.path) { return false; }
        match (&self.owner, &source.origin) {
            (Owner::File { binding, document }, NativeOrigin::Asset { binding: current, document: doc, .. }) =>
                self.node != source.node && binding.same_model(current) && document.ptr_eq(&Arc::downgrade(doc)),
            (Owner::Scene { edits, revision, index, id, hash, main }, NativeOrigin::Scene { object, edits: current, hash: version, .. }) =>
                object.revision == *revision && current.identity() == *edits && state.scene_document.as_ref().is_some_and(|s| {
                    if *main { s.input.index != *index && s.input.record.id != *id }
                    else { s.input.index == *index && s.input.record.id == *id && self.node != source.node && hash == version }
                }),
            _ => false,
        }
    }
}

impl MeshEditState {
    pub(crate) fn operand_caption(&self, locale: EditorLocale) -> Option<String> {
        let operand = self.operand.as_ref()?;
        let name: String = operand.name.chars().take(12).collect();
        let hint = if operand.compatible(self) { "" } else {
            crate::ui::gltf_browser::content::localized(locale, " · 另选 A", " · Pick A")
        };
        Some(format!("B · {name}{hint}"))
    }

    pub(crate) fn object_action_available(&self, action: ObjectAction) -> bool {
        if action == ObjectAction::ClearOperand { return self.operand.is_some(); }
        if self.surface_document().is_none() || self.modifiers().is_some() || self.stale_modifiers() { return false; }
        match action {
            ObjectAction::Separate => self.kind == MeshElementKind::Face && !self.selected.is_empty()
                && self.surface_mesh().is_some_and(|mesh| self.selected.len() < mesh.faces().len()),
            ObjectAction::Join | ObjectAction::Boolean(_) => self.operand.as_ref().is_some_and(|b| b.compatible(self)),
            _ => true,
        }
    }

    pub(super) fn object_action(&mut self, action: ObjectAction, ops: &'static TopologyOperations,
        session: &EditorAuthoringSession, documents: Option<&DocumentState>) -> Result<String, String> {
        use ObjectAction::*;
        if !self.object_action_available(action) {
            return Err(if self.modifiers().is_some() || self.stale_modifiers() { "请先应用或移除修改器" }
                else if action == Separate { "请在面模式选取部分面，原网格需至少保留一个面" }
                else { "请在同一文档中重新标记另一个网格为 B" }.into());
        }
        match action {
            ClearOperand => { self.operand = None; return Ok("已清除 B".into()); }
            MarkOperand => {
                self.operand = Some(Operand::mark(self)?);
                return Ok(MARKED_B.into());
            }
            _ => {}
        }
        let documents = documents.ok_or("工程文件尚未就绪")?;
        let scene = self.scene_document.clone().filter(|s| s.input.main_scene());
        let mesh = self.surface_mesh().cloned().ok_or("工作网格尚未就绪")?;
        let selected = self.selected.clone();
        let transfer = SelectionTransfer::Elements(MeshElementKind::Face, Default::default());
        let mut other = None;
        let mut transform = None;
        let change = if action == Separate {
            scene.is_some().then_some(MainMeshChange::Separate)
        } else {
            let b = self.operand.as_ref().ok_or("未指定 B")?;
            other = Some(b.node);
            if let Owner::Scene { main: true, index, id, .. } = &b.owner {
                let record = session.draft.as_ref().and_then(|s| s.placements.placements.get(*index))
                    .filter(|record| record.id == *id).ok_or("B 已变化")?;
                let world = self.surface_source().ok_or("网格 A 已变化")?.world;
                transform = Some(world.inverse() * b.world);
                Some(MainMeshChange::Consume { index: *index, record: record.clone() })
            } else { None }
        };
        self.queue_document_edit(session, documents, MeshCommitKind::Surface, transfer, move |document, node, cancel| {
            let result = if let Some(b) = other {
                let prepared = match &change {
                    Some(MainMeshChange::Consume { record, .. }) =>
                        Some(feathrise_editor_scene_glb::surface::with_operand(scene.as_deref().ok_or("场景文档已变化")?, record, cancel)?),
                    _ => None,
                };
                let (document, b) = prepared.as_ref().map_or((document, b), |(doc, index)| (doc.as_ref(), *index));
                document.join_mesh_nodes(node, b, transform, action == Boolean(BooleanOperation::Difference),
                    scene.is_some(), cancel, |draft, split| {
                        if let Boolean(operation) = action { apply_boolean(draft, node, split, ops, operation, cancel)?; }
                        Ok(())
                    })?
            } else {
                document.separate_mesh_faces(node, &selected.source_triangles(&mesh, cancel)?, cancel)?
            };
            Ok(Some((Arc::new(result), change)))
        })?;
        self.jobs.guard_commit(Some(CommitGuard::Object));
        self.sculpt.active = None;
        self.surface.open = false;
        Ok("正在计算网格，Esc 取消".into())
    }
}

/// 裁去完全消失的图元后，输入、来源插值和输出必须仍按同一顺序配对，避免串用材质或 UV。
fn apply_boolean(draft: &mut GlbStructure, node: usize, split: usize, ops: &TopologyOperations,
    operation: BooleanOperation, cancel: &AtomicBool) -> Result<(), String> {
    let (_, parts, _) = read_native_mesh_geometry(draft, node, cancel)?;
    let output = (ops.boolean)(&parts, split, operation, cancel)?;
    if parts.len() != output.len() { return Err("布尔结果与来源图元数量不一致".into()); }
    let kept: Vec<_> = output.iter().enumerate().filter_map(|(i, p)| (!p.indices.is_empty()).then_some(i)).collect();
    if kept.is_empty() { return Err("布尔结果为空，原网格已保留".into()); }
    if kept.len() != parts.len() { draft.retain_mesh_primitives(node, &kept)?; }
    let (input, result): (Vec<_>, Vec<_>) = parts.into_iter().zip(output).filter(|(_, p)| !p.indices.is_empty()).unzip();
    let mesh = draft.node(node)?.mesh.ok_or("布尔目标缺少网格")?;
    apply_topology(draft, node, mesh, &input, Arc::new(result), cancel)?;
    Ok(())
}
