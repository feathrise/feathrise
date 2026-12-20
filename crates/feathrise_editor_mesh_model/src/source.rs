//! 原生图元统一读取基础位置、索引与静置形态，不持有文档或文件身份。
use bevy::math::Vec3;
use feathrise_editor_animation_model::data::GlbStructure;
use std::sync::atomic::{AtomicBool, Ordering};

pub fn read_native_mesh_geometry(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, Vec<Option<Vec<Vec3>>>), String>
{
    verify_native_mesh_partition(document, node, cancel)?;
    let mesh = document.node(node)?.mesh.ok_or("所选节点没有网格")?;
    let weights = document.default_morph_weights(node, mesh)?;
    let mut primitives = Vec::new();
    let mut offsets = Vec::new();
    for primitive in 0..document.primitive_count(node)? {
        if cancel.load(Ordering::Acquire) { return Err("网格读取已取消".into()); }
        primitives.push(document.primitive_geometry(node, primitive)?);
        offsets.push(document.primitive_morph_offsets(mesh, primitive, &weights, cancel)?);
    }
    Ok((mesh, primitives, offsets))
}

/// 【需求设计】完整作者网格重投影接入前，不能把已验证分片中的任一绘制节点当成独立网格改写。
/// 过期关联继续按标准 GLB 读取；不限制关节总数，也不阻止同文件的无关节点。
pub fn verify_native_mesh_partition(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(), String> {
    let view = document.authoring_view(cancel)?;
    if view.drawing(node).is_some() {
        return Err("此节点属于蒙皮作者分片，完整网格编辑尚未就绪；原草稿已保留".into());
    }
    Ok(())
}
