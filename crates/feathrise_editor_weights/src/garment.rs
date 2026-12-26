//! 静置修权页的服装绑定与局部操作。新增节点交给原结构历史，已有图元走原调权单槽。

use super::{animation::AnimationEditorState, panel::Action, resources::*, systems::{Target, queue, retire}};
use feathrise_editor_glb_model::weights::{ExternalTransfer, Operation};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) fn apply(state: &mut WeightEditor, target: &Target, animation: Option<&mut AnimationEditorState>,
    action: Action, retirement: Option<&mut feathrise_editor_core::retirement::AuthoringRetirement>) -> Result<(), String>
{
    let session = state.session.as_mut().ok_or("请先进入修权")?;
    let surface = session.surface;
    if action == Action::TransferSource {
        session.transfer_source = Some(surface);
        let source = BodySnapshot { key: session.key.clone(), source: session.source.clone(), doc: session.doc.clone(), surface,
            weights: session.drafts[surface].weights.clone() };
        if let Some(previous) = state.copied_body.replace(source) { retire(previous, retirement); }
        state.notice = "已设为来源，可切到另一个图元或 GLB 传递权重".into();
        return Ok(());
    }
    if action == Action::BindGarment {
        let animation = animation.ok_or("角色文档尚未打开")?;
        let copy = target.garment().cloned().ok_or("请先从 GLB 网格对象复制为服装")?;
        let key = session.key.clone();
        let path = key.root.join(&key.path);
        if session.dirty() { return Err("请等待身体权重写入模型文档".into()); }
        if copy.document.source_path() == path && copy.node == session.doc.surface(surface).node {
            return Err("请选择身体图元，不能把身体本身再绑定为服装".into());
        }
        let cursor = animation.sessions.get(&path).ok_or("角色文档已关闭")?.cursor;
        let source = session.source.clone();
        let baseline = source.clone();
        let document = session.doc.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        animation.queue_model_structure_edit_from(&path, &source, session.owner, move |structure| {
            feathrise_editor_animation_model::data::verify_scene_document_mesh_edit_base(&baseline)?;
            copy.document.inspect_structure(|garment| {
                document.bind_garment(surface, structure, garment, copy.node, &copy.root, &token)
            })
        })?;
        state.commit = Some(Commit::Garment { key, source, cursor, cancel });
        state.notice = "正在绑定已复制服装并传递身体权重…".into();
        return Ok(());
    }
    let selection_only = session.mask;
    if selection_only && session.drafts[surface].selection.is_empty() { return Err("请先选择顶点或关闭「仅选区」".into()); }
    let locks = session.current_locks().clone();
    let inspect = action == Action::Inspect;
    let operation = if action == Action::Transfer {
        let strength = session.transfer_strength;
        let (source, weights, external) = if let Some(index) = session.transfer_source.filter(|&index| index != surface) {
            (index, session.drafts[index].weights.clone(), None)
        } else {
            let session = state.session.as_ref().ok_or("目标已失效")?;
            let body = state.external_body(session).ok_or("请切换到要接收权重的服装图元")?;
            let transfer = ExternalTransfer { body: body.doc.clone(), source: body.source.clone(), target: session.source.clone() };
            (body.surface, body.weights.clone(), Some(transfer))
        };
        Operation::Transfer { source, external, weights, locks, selection_only, strength }
    } else {
        Operation::Clean { threshold: session.clean_threshold, locks, selection_only, inspect }
    };
    queue(state, operation, if inspect { Reason::Inspect } else { Reason::Edit });
    Ok(())
}
