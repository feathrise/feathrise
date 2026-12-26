//! 源 GLB 网格的几何摘要及变换应用。仅在后台重写受影响的几何访问器。

mod accessor;
mod polygons;
mod parts;
mod seams;
pub use polygons::{EditFace, MeshEditingData};
mod frames;
mod humanoid;
pub use humanoid::{HumanoidPose, HumanoidSpec};
mod meshopt;
pub(super) mod modifiers;
pub use modifiers::{MeshModifierEdit, MeshModifiers};
mod morph_geometry; // 建模与权重工具共用冻结的形态位置与默认权重。
mod position;
mod preview;
mod projection;
mod skin_partition;
mod surface; // UV、逐面材质与内嵌图片共用原生网格的写时复制和访问器编码。
mod topology;
pub use surface::MeshSurfaceEdit;
pub use position::{PrimitivePositionEdit, PrimitivePositionTransform};
pub use skin_partition::{GlbAuthorSkinParts, GlbAuthoringNode, GlbAuthoringView, GlbSkinPart, GlbSkinPartSource, GlbSkinPartition, GlbSkinParts, GlbWideWeights};
pub use topology::{BevelCorner, ExtrusionSide, PrimitiveTopologyEdit, PrimitiveVertexSource, VertexSource};

use super::{
    GlbStructure, check_static_ancestors, check_unbound, checked_trs, index_field, index_value,
    invert, list, object_at, preserved_local, publish_node_mesh, push, write_trs,
};
use crate::data::{
    reader::float_array,
    writer::append_accessor,
};
use bevy::{math::DVec3, prelude::{Mat4, Transform, Vec3, Vec4}};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshGeometry {
    pub vertices: usize,
    pub triangles: usize,
    pub size: Option<Vec3>,
    /// 有材质表才可替换；未显式指定材质的图元也拥有默认槽。
    pub replaceable_slots: usize,
}

impl crate::data::AnimationDocument {
    /// 只改动画或材质槽时仍在读取同一份网格元数据，真正替换几何或重新读盘才换代。
    pub fn same_geometry_source(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.source, &other.source)
    }

    /// 结构草稿已经有自己的冻结 JSON。读取摘要只借用它，不为属性区重新编码整模。
    pub fn mesh_geometry(&self, node: usize) -> Option<MeshGeometry> {
        MeshGeometry::read(&self.source.json, self.disk_mesh_index(node)?)
    }
}

impl GlbStructure {
    /// 作者分片元数据也可能是原网格的唯一额外持有者，节点计数不能忽略它。
    pub(super) fn mesh_is_shared(&self, mesh: usize) -> Result<bool, String> {
        if list(&self.json, "nodes")?.iter()
            .filter(|node| node["mesh"].as_u64() == Some(mesh as u64)).take(2).count() == 2 {
            return Ok(true);
        }
        // 未知或损坏的关联不能证明没有引用；写时复制保留其原始资源与标准 GLB 回退。
        Ok(self.partitioned_skin_sources().map_or(true, |sources|
            sources.iter().any(|(_, source, _)| *source == mesh)))
    }

    /// 独立 GLB 的形态键选择使用原图元的局部坐标和三角拓扑。
    pub fn primitive_geometry(&self, node: usize, primitive: usize) -> Result<(Vec<Vec3>, Vec<u32>), String> {
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        self.primitive_geometry_for_mesh(mesh, primitive)
    }

    /// 候选边界和建模读取使用同一解码器，过期时可中断大顶点及索引扫描。
    pub fn primitive_geometry_cancellable(&self, node: usize, primitive: usize, cancel: &AtomicBool)
        -> Result<(Vec<Vec3>, Vec<u32>), String> {
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        self.primitive_geometry_for_mesh_inner(mesh, primitive, Some(cancel))
    }

    /// 作者视图已经核验节点与原网格的关系，继续复用同一访问器和拓扑解码。
    fn primitive_geometry_for_mesh(&self, mesh: usize, primitive: usize) -> Result<(Vec<Vec3>, Vec<u32>), String> {
        self.primitive_geometry_for_mesh_inner(mesh, primitive, None)
    }

    fn primitive_geometry_for_mesh_inner(&self, mesh: usize, primitive: usize,
        cancel: Option<&AtomicBool>) -> Result<(Vec<Vec3>, Vec<u32>), String> {
        accessor::check_cancel(cancel)?;
        let primitive = object_at(object_at(&self.json, "meshes", mesh)?, "primitives", primitive)?;
        if primitive.pointer("/extensions/KHR_draco_mesh_compression").is_some() {
            return Err("当前图元的 Draco 压缩几何无法用于形态键选择".into());
        }
        let position = index_field(&primitive["attributes"], "POSITION")?;
        let source = match cancel {
            Some(cancel) => self.read_vertex_accessor_cancellable(position, cancel)?,
            None => self.read_vertex_accessor(position)?,
        };
        if source.dimensions != 3 || !matches!(source.component_type, 5120 | 5121 | 5122 | 5123 | 5126) {
            return Err("GLB 顶点位置类型无效".into());
        }
        let mut positions = Vec::new();
        positions.try_reserve_exact(source.count).map_err(|_| "无法分配 GLB 顶点位置")?;
        for index in 0..source.count {
            if index % 4096 == 0 { accessor::check_cancel(cancel)?; }
            let vertex = source.element(index)?;
            positions.push(Vec3::new(source.component(vertex, 0)? as f32, source.component(vertex, 1)? as f32, source.component(vertex, 2)? as f32));
        }
        let mode = primitive.get("mode").map(index_value).transpose()?.unwrap_or(4);
        let indices = self.triangle_indices_inner(primitive, positions.len(), mode as u64, cancel)?;
        Ok((positions, indices))
    }

    /// 直接读取访问器元数据，不为显示属性解码整份网格。
    pub fn mesh_geometry(&self, index: usize) -> Option<MeshGeometry> {
        MeshGeometry::read(&self.json, self.node(index).ok()?.mesh?)
    }
}

impl MeshGeometry {
    fn read(json: &Value, mesh: usize) -> Option<Self> {
        let primitives = list(object_at(json, "meshes", mesh).ok()?, "primitives").ok()?;
        let mut geometry = MeshGeometry {
            vertices: 0,
            triangles: 0,
            size: None,
            replaceable_slots: if crate::data::material_slots::has_material_choices(json) { primitives.len() } else { 0 },
        };
        let mut seen = HashSet::new();
        let mut bounds = Some((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)));
        for primitive in primitives {
            let position = index_field(&primitive["attributes"], "POSITION").ok()?;
            let accessor = object_at(json, "accessors", position).ok()?;
            let count = index_field(accessor, "count").ok()?;
            if seen.insert(position) {
                geometry.vertices = geometry.vertices.checked_add(count)?;
                bounds = bounds.and_then(|(low, high)| {
                    let (min, max) = (accessor.get("min")?, accessor.get("max")?);
                    let min = Vec3::from_array(float_array(Some(min), [0.0; 3]).ok()?);
                    let max = Vec3::from_array(float_array(Some(max), [0.0; 3]).ok()?);
                    Some((low.min(min), high.max(max)))
                });
            }
            let corners = primitive.get("indices").map_or(Some(count), |indices| {
                let accessor =
                    object_at(json, "accessors", index_value(indices).ok()?).ok()?;
                index_field(accessor, "count").ok()
            })?;
            geometry.triangles =
                geometry
                    .triangles
                    .checked_add(match primitive["mode"].as_u64().unwrap_or(4) {
                        4 => corners / 3,
                        5 | 6 => corners.saturating_sub(2),
                        _ => 0,
                    })?;
        }
        geometry.size = bounds
            .map(|(low, high)| high - low)
            .filter(|size| size.is_finite());
        (!primitives.is_empty()).then_some(geometry)
    }
}

impl super::AnimationDocument {
    /// 局部顶点减去偏移，节点原点沿相同局部向量移动。主场景的位姿由摆放历史统一写回，
    /// 此处只改变它的网格，避免覆盖尚未保存的旋转和缩放，或在联合保存时叠加两次位移。
    pub fn move_mesh_origin(&self, node: usize, offset: Vec3, placement: bool, cancel: &AtomicBool)
        -> Result<Option<Self>, String> {
        if !offset.is_finite() { return Err("原点坐标无效".into()); }
        if offset == Vec3::ZERO { return Ok(None); }
        let previous = self.structure_snapshot()?;
        let mut next = previous.as_ref().clone();
        let bake = Mat4::from_translation(-offset);
        let poses = if placement {
            if !previous.node(node)?.children.is_empty() {
                return Err("请先移出主场景网格的子节点，再设置原点".into());
            }
            Vec::new()
        } else {
            let mut remaining = previous.node_transform(node)?;
            let translation = remaining.transform_point(offset);
            if translation == remaining.translation { return Err("原点偏移小于当前节点可保存的精度".into()); }
            remaining.translation = translation;
            previous.baked_poses(node, remaining, bake)?
        };
        next.prepare_surface(node)?;
        next.bake_geometry(node, bake, cancel)?;
        previous.finish_surface(node, &mut next, |draft| {
            for (index, pose) in poses { write_trs(&mut draft.json["nodes"][index], pose); }
            Ok(())
        })?;
        accessor::check_cancel(Some(cancel))?;
        self.adopt_structure(next)
    }
}

impl GlbStructure {
    /// 归零指定分量时，把差额折入几何并补偿子节点，保留编辑前的世界形状。
    pub fn bake_mesh_transform(
        &mut self,
        index: usize,
        remaining: Transform,
    ) -> Result<bool, String> {
        let original = self.node_transform(index)?;
        let remaining = checked_trs(remaining)?;
        if original == remaining {
            return Ok(false);
        }
        let bake = invert(remaining.to_matrix())? * original.to_matrix();
        let poses = self.baked_poses(index, remaining, bake)?;
        self.bake_geometry(index, bake, &AtomicBool::new(false))?;
        for (node, pose) in poses { write_trs(&mut self.json["nodes"][node], pose); }
        Ok(true)
    }

    /// 应用变换与移动原点共用子节点补偿。先检查整组姿态，失败时不发布部分结果。
    fn baked_poses(&self, index: usize, remaining: Transform, bake: Mat4)
        -> Result<Vec<(usize, Transform)>, String> {
        let mut poses = vec![(index, checked_trs(remaining)?)];
        for child in self.node(index)?.children {
            if let Some(local) = preserved_local(&self.json, child, bake)? {
                poses.push((child, local));
            }
        }
        self.ensure_bones_unlocked(poses.iter().map(|&(node, _)| node))?;
        Ok(poses)
    }

    fn bake_geometry(&mut self, index: usize, bake: Mat4, cancel: &AtomicBool) -> Result<(), String> {
        let node = self.node(index)?;
        let mesh_index = node.mesh.ok_or("请选择源 GLB 内的网格")?;
        let source = object_at(&self.json, "nodes", index)?;
        if source.get("camera").is_some()
            || source.pointer("/extensions/KHR_lights_punctual").is_some()
            || source
                .pointer("/extensions/EXT_mesh_gpu_instancing")
                .is_some()
        {
            return Err("附带相机、灯光或 GPU 实例的网格请在 Blender 中应用变换".into());
        }
        check_unbound(&self.json, &HashSet::from([index]))?;
        check_static_ancestors(&self.json, [index])
            .map_err(|_| "该网格含变换动画，无法直接应用变换")?;
        let mut mesh = object_at(&self.json, "meshes", mesh_index)?.clone();
        let mut draft = self.json.clone();
        let mut output = crate::data::writer::AppendBuffer::from_structure(self, &draft, Some(cancel))?;
        self.transform_primitives(&mut mesh, bake, false, &mut draft, &mut output.bytes, cancel)?;
        let shared = self.mesh_is_shared(mesh_index)?;
        publish_node_mesh(&mut draft, index, mesh_index, mesh, shared)?;
        let mut polygons = self.checked_faces(mesh_index).unwrap_or_default();
        let mut seams = self.uv_seams(index)?;
        if bake.determinant() < 0.0 {
            Self::mirror_mesh_metadata(&mut polygons, &mut seams);
        }
        self.adopt_output(draft, output)?;
        self.set_edit_faces_checked(index, &polygons, Some(cancel))?;
        self.replace_uv_seams(index, &seams)?;
        Ok(())
    }

    fn mirror_mesh_metadata(polygons: &mut [EditFace], seams: &mut [(usize, usize)]) {
        // 反射将三角 [a,b,c] 改成 [a,c,b]，原 ab、bc、ca 对应新起始角 2、1、0。
        for (_, corner) in seams {
            *corner = *corner / 3 * 3 + (2 - *corner % 3);
        }
        for face in polygons {
            face.boundary[1..].reverse();
            for corner in &mut face.boundary {
                *corner = *corner / 3 * 3 + [0, 2, 1][*corner % 3];
            }
        }
    }

    /// 应用变换与合并源网格共用局部空间换算。差集的切面额外反转法线，
    /// 其绕序由布尔运算决定，不能在此再反转一次。
    fn transform_primitives(&self, mesh: &mut Value, bake: Mat4, invert_normals: bool,
        draft: &mut Value, binary: &mut Vec<u8>, cancel: &AtomicBool) -> Result<(), String> {
        let normals = invert(bake)?.transpose();
        let mirrored = bake.determinant() < 0.0;
        let linear_changed = [bake.x_axis, bake.y_axis, bake.z_axis] != [Vec4::X, Vec4::Y, Vec4::Z];
        let mut remapped = HashMap::new();
        for primitive in mesh["primitives"]
            .as_array_mut()
            .ok_or("GLB 网格缺少图元")?
        {
            if primitive.get("targets").is_some()
                || primitive
                    .pointer("/extensions/KHR_draco_mesh_compression")
                    .is_some()
            {
                return Err("含形态目标或压缩几何的网格请在 Blender 中应用变换".into());
            }
            let position = index_field(&primitive["attributes"], "POSITION")?;
            let vertex_count = index_field(object_at(&self.json, "accessors", position)?, "count")?;
            for (name, dimensions) in [("POSITION", 3), ("NORMAL", 3), ("TANGENT", 4)] {
                if (name == "POSITION" && bake == Mat4::IDENTITY)
                    || (name != "POSITION" && !linear_changed && !invert_normals) {
                    continue;
                }
                let Some(accessor) = primitive["attributes"].get(name) else {
                    continue;
                };
                let source = index_value(accessor)?;
                let key = (name, source);
                let replacement = if let Some(&replacement) = remapped.get(&key) {
                    replacement
                } else {
                    let info = object_at(&self.json, "accessors", source)?;
                    self.buffer_view(info)?;
                    if info.get("sparse").is_some() || info["componentType"].as_u64() != Some(5126) {
                        return Err(format!("应用变换需要非稀疏的 FLOAT 属性 {name}"));
                    }
                    // 与网格手势按同一属性视图读取，避免逐图元、逐属性拼接整份草稿。
                    let mut values = self.read_frames(&primitive["attributes"], name, vertex_count, dimensions, Some(cancel))?
                        .ok_or("缺少待变换的顶点属性")?;
                    let (mut min, mut max) =
                        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                    for (i, vertex) in values.chunks_exact_mut(dimensions).enumerate() {
                        if i % 4096 == 0 { accessor::check_cancel(Some(cancel))?; }
                        let vector = Vec3::new(vertex[0], vertex[1], vertex[2]);
                        let value = match name {
                            "POSITION" => bake.transform_point3(vector),
                            "NORMAL" if invert_normals => -normalized(normals, vector)?,
                            "NORMAL" => normalized(normals, vector)?,
                            _ => normalized(bake, vector)?,
                        };
                        if !value.is_finite() {
                            return Err("应用后顶点超出浮点范围".into());
                        }
                        vertex[..3].copy_from_slice(&value.to_array());
                        min = min.min(value);
                        max = max.max(value);
                        if dimensions == 4 && mirrored != invert_normals {
                            vertex[3] = -vertex[3];
                        }
                    }
                    let replacement = crate::data::writer::append_accessor_cancellable(
                        draft, binary, &values, dimensions, false, cancel)?;
                    let info_out = &mut draft["accessors"][replacement];
                    if name == "POSITION" {
                        info_out["min"] = json!(min.to_array());
                        info_out["max"] = json!(max.to_array());
                    }
                    for key in ["name", "extras"] {
                        if let Some(value) = info.get(key) {
                            info_out[key] = value.clone();
                        }
                    }
                    remapped.insert(key, replacement);
                    replacement
                };
                primitive["attributes"][name] = json!(replacement);
            }
            if mirrored && let mode @ 4..=6 = primitive["mode"].as_u64().unwrap_or(4) {
                // 镜像消去节点行列式的负号，同时翻转绕序和切线手性以保留剔除与法线贴图。
                let mut indices = self.triangle_indices_inner(primitive, vertex_count, mode, Some(cancel))?;
                for triangle in indices.chunks_exact_mut(3) {
                    triangle.swap(1, 2);
                }
                primitive["indices"] = json!(append_indices_checked(draft, binary, &indices, Some(cancel))?);
                primitive["mode"] = json!(4);
            }
        }
        Ok(())
    }

    fn buffer_view<'a>(&'a self, accessor: &Value) -> Result<&'a Value, String> {
        let view = object_at(
            &self.json,
            "bufferViews",
            index_field(accessor, "bufferView")?,
        )?;
        if view
            .pointer("/extensions/EXT_meshopt_compression")
            .is_some()
        {
            return Err("压缩网格请在 Blender 中应用变换".into());
        }
        Ok(view)
    }

    fn triangle_indices_inner(&self, primitive: &Value, vertices: usize, mode: u64,
        cancel: Option<&AtomicBool>) -> Result<Vec<u32>, String> {
        accessor::check_cancel(cancel)?;
        let indices = if let Some(index) = primitive.get("indices") {
            let index = index_value(index)?;
            let source = match cancel {
                Some(cancel) => self.read_vertex_accessor_cancellable(index, cancel)?,
                None => self.read_vertex_accessor(index)?,
            };
            if source.dimensions != 1 || source.normalized || !matches!(source.component_type, 5121 | 5123 | 5125) {
                return Err("GLB 三角索引类型无效".into());
            }
            let mut indices = Vec::new();
            indices.try_reserve_exact(source.count).map_err(|_| "无法分配 GLB 三角索引")?;
            for index in 0..source.count {
                if index % 4096 == 0 { accessor::check_cancel(cancel)?; }
                indices.push(source.component(source.element(index)?, 0)? as u32);
            }
            indices
        } else {
            let end = u32::try_from(vertices).map_err(|_| "GLB 顶点索引越界")?;
            let mut indices = Vec::new();
            indices.try_reserve_exact(vertices).map_err(|_| "无法分配 GLB 三角索引")?;
            for index in 0..end {
                if index % 4096 == 0 { accessor::check_cancel(cancel)?; }
                indices.push(index);
            }
            indices
        };
        if indices.len() < 3 {
            return Err("GLB 三角索引越界或不完整".into());
        }
        for block in indices.chunks(4096) {
            accessor::check_cancel(cancel)?;
            if block.iter().any(|&index| index as usize >= vertices) {
                return Err("GLB 三角索引越界或不完整".into());
            }
        }
        if mode == 4 && indices.len() % 3 == 0 { return Ok(indices); }
        if !matches!(mode, 5 | 6) { return Err("GLB 三角索引数量不完整".into()); }
        let count = indices.len().checked_sub(2).and_then(|count| count.checked_mul(3))
            .ok_or("GLB 三角索引数量溢出")?;
        let mut triangles = Vec::new();
        triangles.try_reserve_exact(count).map_err(|_| "无法分配 GLB 三角索引")?;
        for (step, corner) in indices.windows(3).enumerate() {
            if step % 4096 == 0 { accessor::check_cancel(cancel)?; }
            let triangle = if mode == 6 { [indices[0], corner[1], corner[2]] }
                else if step % 2 == 0 { [corner[0], corner[1], corner[2]] }
                else { [corner[1], corner[0], corner[2]] };
            triangles.extend_from_slice(&triangle);
        }
        Ok(triangles)
    }
}

/// 新建曲面与平滑着色按同一空间点和面角累计，避免对角线和 UV 拆点改变法线。
fn accumulate_normals(face: [(usize, DVec3); 3], sums: &mut HashMap<usize, DVec3>) -> Option<()> {
    let [a,b,c] = face.map(|(_, p)| p);
    let normal = (b-a).cross(c-a).try_normalize()?;
    for i in 0..3 {
        let (id,p) = face[i];
        let u = face[(i+1)%3].1 - p;
        let v = face[(i+2)%3].1 - p;
        let angle = u.cross(v).length().atan2(u.dot(v));
        *sums.entry(id).or_default() += normal * angle;
    }
    Some(())
}

fn normalized(matrix: Mat4, vector: Vec3) -> Result<Vec3, String> {
    matrix
        .transform_vector3(vector)
        .try_normalize()
        .ok_or_else(|| "应用后网格法线或切线无效".into())
}

fn append_indices(
    json: &mut Value,
    binary: &mut Vec<u8>,
    indices: &[u32],
) -> Result<usize, String> {
    append_indices_checked(json, binary, indices, None)
}

fn append_indices_checked(json: &mut Value, binary: &mut Vec<u8>, indices: &[u32],
    cancel: Option<&AtomicBool>) -> Result<usize, String> {
    let start = binary.len(); // 位置先写入四字节对齐的 FLOAT 数据。
    let length = indices.len().checked_mul(4).ok_or("GLB 三角索引过大")?;
    start
        .checked_add(length)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or("GLB 缓冲超过 4 GiB")?;
    binary
        .try_reserve(length)
        .map_err(|_| "无法分配 GLB 三角索引缓冲")?;
    for block in indices.chunks(4096) {
        accessor::check_cancel(cancel)?;
        for index in block { binary.extend(index.to_le_bytes()); }
    }
    let view = list(json, "bufferViews")?.len();
    push(
        json,
        "bufferViews",
        json!({"buffer":0,"byteOffset":start,"byteLength":length,"target":34963}),
    );
    let accessor = list(json, "accessors")?.len();
    push(
        json,
        "accessors",
        json!({"bufferView":view,"componentType":5125,"count":indices.len(),"type":"SCALAR"}),
    );
    Ok(accessor)
}
