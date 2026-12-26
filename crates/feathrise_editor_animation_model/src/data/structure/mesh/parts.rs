//! 对象级网格事务。三种建模入口共用同一份局部几何、面角映射和场景配方校验。
mod partition;
#[cfg(test)]
mod tests;

use super::{EditFace, GlbStructure, accessor::check_cancel, check_static_ancestors, check_unbound,
    index_field, invert, json, list, modifiers, object_at, publish_node_mesh, push};
use super::super::{AnimationDocument, GlbParent, Hierarchy, accumulate, attach, detach};
use crate::data::writer::AppendBuffer;
use bevy::prelude::Mat4;
use feathrise_scene_content::SCENE_MOTION_MATERIAL_TRACKS_EXTRA;
use serde_json::Value;
use std::{collections::HashSet, sync::atomic::AtomicBool};

impl AnimationDocument {
    /// 三角地址来自公共面选区，提交时只产生一份包含新旧两个网格的结构历史。
    pub fn separate_mesh_faces(&self, node: usize, triangles: &[(usize, usize)], cancel: &AtomicBool)
        -> Result<Self, String> {
        let next = self.inspect_structure(|glb| glb.separate_mesh_faces(node, triangles, cancel))?;
        self.adopt_structure(next)?.ok_or_else(|| "分离没有产生新的网格".into())
    }

    /// source_to_target 由仍有摆放草稿的场景提供，普通 GLB 直接取文件内两条父链。
    /// 布尔运算在两个操作数已处于同一空间后执行，共享目标身份、撤销和保存。
    pub fn join_mesh_nodes(&self, target: usize, source: usize, source_to_target: Option<Mat4>,
        invert_source_normals: bool, retain_source: bool, cancel: &AtomicBool,
        edit: impl FnOnce(&mut GlbStructure, usize) -> Result<(), String>) -> Result<Self, String> {
        let next = self.inspect_structure(|glb| glb.join_mesh_nodes(target, source, source_to_target,
            invert_source_normals, retain_source, cancel, edit))?;
        self.adopt_structure(next)?.ok_or_else(|| "合并没有产生新的网格".into())
    }
}

impl GlbStructure {
    /// 只接收可独立重组的静态三角网格。已有动画、蒙皮或修改器不能被静默烘焙或丢失。
    fn check_part_node(&self, node: usize) -> Result<usize, String> {
        let raw = object_at(&self.json, "nodes", node)?;
        let mesh = index_field(raw, "mesh").map_err(|_| "请选择两个网格对象或要分离的网格")?;
        let value = object_at(&self.json, "meshes", mesh)?;
        check_unbound(&self.json, &HashSet::from([node]))?;
        if raw.get("extensions").is_some() || raw.get("camera").is_some() || value.get("extensions").is_some() {
            return Err("附带相机或扩展的网格不能直接合并或分离".into());
        }
        if value["extras"].get(modifiers::KEY).is_some() {
            return Err("请先应用或移除修改器，再合并或分离网格".into());
        }
        let primitives = list(value, "primitives")?;
        if primitives.is_empty() || primitives.iter().any(|p| !matches!(p["mode"].as_u64().unwrap_or(4), 4..=6)
            || p.get("targets").is_some() || p["attributes"].get("JOINTS_0").is_some()
            || p.pointer("/extensions/KHR_draco_mesh_compression").is_some()) {
            return Err("合并和分离需要不含蒙皮、形态键和 Draco 压缩的三角网格".into());
        }
        // 材质轨道只在 extras 中引用节点，不一定同时有 glTF 变换轨道。
        let address = format!("node:{node}");
        let id = raw["extras"]["feathrise_id"].as_str();
        for clip in list(&self.json, "animations")? {
            let tracks = &clip["extras"][SCENE_MOTION_MATERIAL_TRACKS_EXTRA];
            if tracks.get(&address).is_some() || id.is_some_and(|key| tracks.get(key).is_some()) {
                return Err("网格带有材质动画，请先处理相关动作".into());
            }
        }
        Ok(mesh)
    }

    /// 结果保留目标节点、局部坐标和材质槽。源节点可在主场景中由外层摆放事务统一移除。
    /// edit 收到的图元顺序为目标在前、来源在后，参数是第一项来源图元的下标。
    pub fn join_mesh_nodes(&self, target: usize, source: usize, source_to_target: Option<Mat4>,
        invert_source_normals: bool, retain_source: bool, cancel: &AtomicBool,
        edit: impl FnOnce(&mut Self, usize) -> Result<(), String>) -> Result<Self, String> {
        check_cancel(Some(cancel))?;
        if source == target { return Err("请选择不同的网格对象".into()); }
        self.check_part_node(target)?;
        self.check_part_node(source)?;
        let hierarchy = Hierarchy::read(&self.json)?;
        let target_path = hierarchy.lineage(GlbParent::Node(target))?;
        let source_path = hierarchy.lineage(GlbParent::Node(source))?;
        let parent = hierarchy.parent(source)?;
        if hierarchy.parent(target_path[0])? != hierarchy.parent(source_path[0])? {
            return Err("两个网格必须在同一 GLB 场景中".into());
        }
        if !retain_source && !self.node(source)?.children.is_empty() {
            return Err("来源网格还有子节点，请先移出子节点".into());
        }
        if !retain_source {
            self.ensure_bones_unlocked([Some(source), parent.node()].into_iter().flatten())?;
            self.check_rig_detach(|i| i == source)?;
        }
        check_static_ancestors(&self.json, target_path.iter().chain(&source_path).copied())
            .map_err(|_| "两个网格或其上级含有变换动画，无法安全合并")?;
        let transform = match source_to_target {
            Some(matrix) => matrix,
            None => invert(accumulate(&self.json, &target_path)?)? * accumulate(&self.json, &source_path)?,
        };
        let mut next = self.clone();
        next.prepare_surface(target)?;
        // 两个节点可能指向同一内置配方。来源只读展开，不把它的网格分离或清除创建参数。
        let mut prepared;
        let from = if self.node_extra(source, "feathrise_builtin")?.is_some() {
            prepared = self.clone();
            prepared.prepare_surface(source)?;
            &prepared
        } else { self };
        let mesh = next.node(target)?.mesh.ok_or("目标网格不存在")?;
        let source_mesh = from.node(source)?.mesh.ok_or("来源网格不存在")?;
        let mut merged = next.json["meshes"][mesh].clone();
        let mut other = from.json["meshes"][source_mesh].clone();
        // 同一空间合并时只改图元引用，不复制整份 BIN；其余情况逐块响应取消。
        if transform != Mat4::IDENTITY || invert_source_normals {
            let mut draft = next.json.clone();
            let mut output = AppendBuffer::from_structure(&next, &draft, Some(cancel))?;
            from.transform_primitives(&mut other, transform, invert_source_normals,
                &mut draft, &mut output.bytes, cancel)?;
            next.adopt_output(draft, output)?;
        }
        let parts = merged["primitives"].as_array_mut().ok_or("目标网格缺少图元")?;
        let offset = parts.len();
        parts.append(other["primitives"].as_array_mut().ok_or("来源网格缺少图元")?);
        let mut faces = next.checked_faces(mesh)?;
        let mut seams = next.uv_seams(target)?;
        let mut added_faces = from.checked_faces(source_mesh)?;
        let mut added_seams = from.uv_seams(source)?;
        if transform.determinant() < 0.0 {
            Self::mirror_mesh_metadata(&mut added_faces, &mut added_seams);
        }
        for face in &mut added_faces { face.primitive += offset; }
        faces.extend(added_faces);
        seams.extend(added_seams.into_iter().map(|(p, c)| (p + offset, c)));
        let shared = next.mesh_is_shared(mesh)?;
        publish_node_mesh(&mut next.json, target, mesh, merged, shared)?;
        next.set_edit_faces_checked(target, &faces, Some(cancel))?;
        next.replace_uv_seams(target, &seams)?;
        check_cancel(Some(cancel))?;
        edit(&mut next, offset)?;
        check_cancel(Some(cancel))?;
        self.finish_surface(target, &mut next, |glb| {
            // 同跨文件移植：只从可见层级移除来源，不重排动画、共享资源和其他节点的索引。
            if !retain_source { detach(&mut glb.json, parent, source); }
            Ok(())
        })?;
        check_cancel(Some(cancel))?;
        Ok(next)
    }
}
