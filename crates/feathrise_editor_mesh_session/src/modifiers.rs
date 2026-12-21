//! 镜像和细分共用一次修改器求值，所有级数成功后才交回文档。
#[cfg(test)]
mod tests;

use super::{MeshEditState, MeshElementKind, mesh_geometry::native_edit_mesh_checked,
    native_source::apply_topology, selection::MeshSelection, types::{ModifierAction, ShapeEdit}};
use feathrise_editor_scene_model::{mesh_session::input::SurfaceEdit, source_glbs};
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{GlbStructure, MeshModifierEdit, MeshModifiers};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn prepare(state: &mut MeshEditState, ops: &'static feathrise_editor_mesh_model::TopologyOperations,
    action: ModifierAction) -> Result<SurfaceEdit, String> {
    if !state.modifier_available(action) { return Err("当前网格没有可操作的修改器".into()); }
    let source = state.surface_source().cloned().ok_or("修改器来源尚未就绪")?;
    let mut options = state.modifiers().unwrap_or_default();
    match action {
        ModifierAction::Mirror => options.mirror_x = !options.mirror_x,
        ModifierAction::Subdivision(delta) => {
            options.subdivisions = options.subdivisions.checked_add_signed(delta).ok_or("细分级数超出可表示范围")?;
        }
        ModifierAction::ToggleBase => options.show_base = !options.show_base,
        _ => {}
    }
    let edit = match action {
        ModifierAction::Remove => MeshModifierEdit::Remove,
        ModifierAction::Apply => MeshModifierEdit::Apply,
        _ => MeshModifierEdit::Set(options),
    };
    let (node, world) = (source.node, source.world);
    state.surface.open = false;
    Ok(Box::new(move |draft, cancel, _| {
        // 内置配方转换及共享网格写时复制可能已分配新的 mesh，身份以本次事务绑定的节点为准。
        let index = draft.node(node)?.mesh.ok_or("修改器目标缺少网格")?;
        draft.edit_mesh_modifiers_cancellable(node, index, edit, cancel, |next, mesh, settings|
            evaluate(ops, next, node, mesh, world, settings, cancel))
    }))
}

fn evaluate(ops: &feathrise_editor_mesh_model::TopologyOperations, draft: &mut GlbStructure, node: usize, index: usize, world: Mat4, settings: MeshModifiers,
    cancel: &AtomicBool) -> Result<(), String> {
    let mirror = settings.mirror_x.then_some(ShapeEdit::Mirror);
    for edit in mirror.into_iter().chain(std::iter::repeat_n(ShapeEdit::SubdivisionSurface, settings.subdivisions as usize)) {
        if cancel.load(Ordering::Acquire) { return Err("已取消修改器求值".into()); }
        // 每级按上一级实际写出的图元、拆角和四边面继续计算，避免串联两套属性插值与角号。
        let (mesh_id, parts, offsets, editing) = source_glbs::read_editable_geometry(draft, node, cancel)?;
        if mesh_id != index { return Err("修改器网格身份已变化".into()); }
        let morph = offsets.iter().any(Option::is_some).then_some(offsets.as_slice());
        let mesh = native_edit_mesh_checked(&parts, morph, world, editing, cancel)?;
        let kind = MeshElementKind::Face;
        let selected = MeshSelection::all_checked(mesh.count(kind), cancel)?;
        let output = (ops.shape)(&parts, &mesh, world, edit, kind, &selected, 0., morph, cancel)?;
        if cancel.load(Ordering::Acquire) { return Err("已取消修改器求值".into()); }
        apply_topology(draft, node, index, &parts, output.primitives, cancel)?;
    }
    Ok(())
}
