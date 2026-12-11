//! 后台读取指定场景的蒙皮，保留 GLB 原始载荷并准备可独立渲染的草稿网格。

use super::{
    influences::{checked, opposite_name},
    posed::skin_points,
    skin_morph::Targets,
    skin_partition::author_rows,
    spatial::{Occlusion, Points},
};
use crate::files::active;
use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use feathrise_editor_glb_model::weights::{
    Joint, MirrorPlane, Skin, SurfaceInfo, VertexWeights,
};
use feathrise_editor_animation_model::data::GlbStructure;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, atomic::AtomicBool},
};

pub(super) struct Surface {
    pub info: SurfaceInfo,
    pub points: Points,
    pub(super) morph: Option<Arc<Targets>>,
    base: Mesh,
}

impl Surface {
    pub(super) fn source_indices(&self) -> Option<&Indices> {
        self.base.indices()
    }

    pub fn geometry(&self) -> (&[[f32; 3]], &[u32]) {
        let Some(VertexAttributeValues::Float32x3(positions)) =
            self.base.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            unreachable!("基础网格保留了原图元顶点次序")
        };
        let Some(Indices::U32(indices)) = self.base.indices() else {
            unreachable!("基础网格保留了三角形索引")
        };
        (positions, indices)
    }

    pub(super) fn has_position_morph(&self) -> bool {
        self.morph.as_ref().is_some_and(|morph| morph.has_positions())
    }

    pub fn mesh(&self, weights: &[VertexWeights], colors: Option<Vec<[f32; 4]>>, cancel: &AtomicBool) -> Result<Mesh, String> {
        active(cancel)?;
        let mut joints = Vec::new();
        let mut values = Vec::new();
        joints.try_reserve_exact(weights.len()).map_err(|_| "无法分配预览关节")?;
        values.try_reserve_exact(weights.len()).map_err(|_| "无法分配预览权重")?;
        for (index, vertex) in weights.iter().enumerate() {
            if index % 2048 == 0 { active(cancel)?; }
            let mut local = [0_u16; 4];
            for (slot, (&joint, &weight)) in vertex.joints.iter().zip(&vertex.weights).enumerate() {
                // 零权重槽也由着色器读取，始终映射到有效的第零槽。
                if weight > 0.0 {
                    local[slot] = u16::try_from(joint).map_err(|_| "当前画面尚未完成关节分片，不能显示此权重")?;
                }
            }
            joints.push(local);
            values.push(vertex.weights);
        }
        active(cancel)?;
        let mut mesh = self.base.clone();
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(joints));
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, VertexAttributeValues::Float32x4(values));
        if let Some(colors) = colors {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        }
        if let Some(morph) = &self.morph { morph.write_mesh(&mut mesh, cancel)?; }
        active(cancel)?;
        Ok(mesh)
    }
}

/// 刚性附件的局部几何与静置遮挡分开保留，动作帧按实际实例变换重建遮挡。
pub(super) struct RigidSurface {
    pub mesh: usize,
    pub primitive: usize,
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// 形态目标按原始图元顶点排列；仅法线或切线目标不改变遮挡坐标。
    pub morphs: Vec<Option<Vec<[f32; 3]>>>,
    has_position_morph: bool,
}

impl RigidSurface {
    pub(super) fn new(mesh: usize, primitive: usize, positions: Vec<[f32; 3]>, indices: Vec<u32>,
        morphs: Vec<Option<Vec<[f32; 3]>>>) -> Self
    {
        // 在后台冻结是否会改变位置，采集每个可见附件时无需遍历全部形态目标。
        let has_position_morph = morphs.iter().any(Option::is_some);
        Self { mesh, primitive, positions, indices, morphs, has_position_morph }
    }

    /// 仅 POSITION 位移会改变拾取与遮挡几何；法线和切线目标仍保留在源文件中。
    pub fn has_position_morph(&self) -> bool { self.has_position_morph }

    pub fn transformed_points(&self, world: Mat4, weights: Option<&[f32]>, cancel: &AtomicBool)
        -> Result<Vec<Vec3>, String>
    {
        GlbStructure::transform_position_morphs(self.positions.iter().copied().map(Vec3::from_array),
            &self.morphs, weights, world, cancel)
    }
}

pub(super) struct Document {
    pub structure: Arc<GlbStructure>,
    pub fallback_reason: Option<String>,
    pub surfaces: Vec<Surface>,
    pub rigid: Vec<RigidSurface>,
    pub skin_position_morph: bool,
    pub occlusion: Occlusion,
    pub extent: f32,
}

#[cfg(test)]
pub(super) fn chunks(bytes: &[u8]) -> Result<(std::ops::Range<usize>, std::ops::Range<usize>), String> {
    let word = |offset: usize| -> Option<usize> {
        Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
    };
    if bytes.get(..4) != Some(b"glTF")
        || word(4) != Some(2)
        || word(8) != Some(bytes.len())
        || bytes.get(16..20) != Some(b"JSON")
    {
        return Err("请选择有效的 GLB 2.0 模型".into());
    }
    let json_len = word(12)
        .filter(|&len| len % 4 == 0)
        .ok_or("GLB JSON 块长度无效")?;
    let next = 20 + json_len;
    if bytes.get(next + 4..next + 8) != Some(b"BIN\0") {
        return Err("权重编辑需要内嵌的 GLB 二进制数据".into());
    }
    let binary_start = next + 8;
    let len = word(next)
        .filter(|&len| len % 4 == 0 && len <= bytes.len() - binary_start)
        .ok_or("GLB 二进制块长度无效")?;
    Ok((20..next, binary_start..binary_start + len))
}

#[derive(Clone, Copy)]
struct SceneNode {
    world: Mat4,
    parent: Option<usize>,
}

fn scene_nodes(doc: &gltf::Document, scene_index: usize, cancel: &AtomicBool) -> Result<Vec<Option<SceneNode>>, String> {
    let scene = doc.scenes().nth(scene_index).ok_or_else(|| format!("GLB 缺少场景 {scene_index}"))?;
    let mut nodes = vec![None; doc.nodes().len()];
    let mut stack: Vec<_> = scene
        .nodes()
        .map(|node| (node, Mat4::IDENTITY, None))
        .collect();
    let mut visited = 0usize;
    while let Some((node, parent_world, parent)) = stack.pop() {
        if visited % 256 == 0 { active(cancel)?; }
        visited = visited.wrapping_add(1);
        let world = parent_world * Mat4::from_cols_array_2d(&node.transform().matrix());
        let index = node.index();
        if nodes[index].replace(SceneNode { world, parent }).is_some() || !world.is_finite() {
            return Err("所选场景的节点层级或变换无效".into());
        }
        for child in node.children() {
            if visited % 256 == 0 { active(cancel)?; }
            visited = visited.wrapping_add(1);
            stack.push((child, world, Some(index)));
        }
    }
    Ok(nodes)
}

/// 按节点缓存最近关节祖先；多个关节共享很深的普通节点链时只遍历一次。
fn nearest_joint_parents(scene: &[Option<SceneNode>], joint_nodes: &[usize], cancel: &AtomicBool)
    -> Result<Vec<Option<usize>>, String>
{
    let mut joint_by_node = vec![None; scene.len()];
    for (index, &node) in joint_nodes.iter().enumerate() {
        joint_by_node[node] = Some(index);
    }
    let mut nearest = vec![None; scene.len()];
    let mut chain = Vec::new();
    let mut result = Vec::with_capacity(joint_nodes.len());
    let mut visited = 0usize;
    for &node in joint_nodes {
        let mut cursor = scene[node].and_then(|entry| entry.parent);
        let mut parent = None;
        while let Some(index) = cursor {
            if visited % 256 == 0 { active(cancel)?; }
            visited = visited.wrapping_add(1);
            if let Some(cached) = nearest[index] {
                parent = cached;
                break;
            }
            if let Some(joint) = joint_by_node[index] {
                parent = Some(joint);
                nearest[index] = Some(parent);
                break;
            }
            chain.push(index);
            cursor = scene[index].and_then(|entry| entry.parent);
        }
        for index in chain.drain(..) { nearest[index] = Some(parent); }
        result.push(parent);
    }
    active(cancel)?;
    Ok(result)
}

fn make_skin(
    source: gltf::Skin<'_>,
    scene: &[Option<SceneNode>],
    buffers: &[Arc<[u8]>],
    cancel: &AtomicBool,
) -> Result<(Arc<Skin>, Vec<Mat4>), String> {
    let mut nodes = Vec::new();
    let mut node_indices = Vec::new();
    for (index, node) in source.joints().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        node_indices.push(node.index());
        nodes.push(node);
    }
    if nodes.is_empty() {
        return Err("蒙皮必须包含关节".into());
    }
    let mut bindings = Vec::with_capacity(nodes.len());
    if source.inverse_bind_matrices().is_some() {
        let matrices = source.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref))
            .read_inverse_bind_matrices().ok_or("逆绑定矩阵数据不可读")?;
        for (index, matrix) in matrices.enumerate() {
            if index % 256 == 0 { active(cancel)?; }
            bindings.push(Mat4::from_cols_array_2d(&matrix));
        }
    } else {
        while bindings.len() < nodes.len() {
            active(cancel)?;
            bindings.resize(bindings.len().saturating_add(256).min(nodes.len()), Mat4::IDENTITY);
        }
    }
    if bindings.len() != nodes.len() {
        return Err("逆绑定矩阵与关节数量不一致".into());
    }
    let parents = nearest_joint_parents(scene, &node_indices, cancel)?;
    let mut joints = Vec::with_capacity(nodes.len());
    for (index, (node, parent)) in nodes.iter().zip(parents).enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        joints.push(Joint {
            node: node.index(),
            name: node
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Joint {}", node.index())),
            parent,
            opposite: None,
            rest: Vec3::ZERO,
        });
    }
    let mut names = BTreeMap::new();
    for (index, joint) in joints.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        names
            .entry(joint.name.to_lowercase())
            .and_modify(|entry| *entry = None)
            .or_insert(Some(index));
    }
    for (index, joint) in joints.iter_mut().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        joint.opposite =
            opposite_name(&joint.name).and_then(|name| names.get(&name).copied().flatten());
    }
    let mut positions = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        positions.push(scene[node.index()].map(|entry| entry.world.transform_point3(Vec3::ZERO))
            .ok_or("蒙皮关节不在所选场景内")?);
    }
    for (index, (joint, &position)) in joints.iter_mut().zip(&positions).enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        joint.rest = position;
    }
    let mut matrices = Vec::with_capacity(nodes.len());
    for (index, (node, bind)) in nodes.iter().zip(&bindings).enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        let matrix = scene[node.index()].expect("已核对所选场景的关节").world * *bind;
        if !matrix.is_finite() { return Err("蒙皮矩阵包含无效数值".into()); }
        matrices.push(matrix);
    }
    // 优先用双臂或双肩恢复角色自身的中面，避免把 GLB 世界 X 轴误认成人物左右。
    let mut pair: Option<(i32, f32, Vec3, Vec3)> = None;
    for (index, joint) in joints.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        let Some(other) = joint.opposite else { continue };
        if index >= other || joints[other].opposite != Some(index) { continue; }
        let a = positions[index];
        let b = positions[other];
        let name = joint.name.to_lowercase();
        let priority = if name.ends_with("leftarm") || name.ends_with("rightarm") || name.contains("shoulder") {
            1
        } else { 0 };
        let candidate = (priority, a.distance_squared(b), a, b);
        if pair.as_ref().is_none_or(|previous| candidate.0.cmp(&previous.0)
            .then(candidate.1.total_cmp(&previous.1)).is_ge()) { pair = Some(candidate); }
    }
    active(cancel)?;
    let mirror = pair.and_then(|(_, _, a, b)| {
        (a - b).with_y(0.0).try_normalize().map(|axis| MirrorPlane {
            center: a.midpoint(b),
            axis,
        })
    });
    Ok((
        Arc::new(Skin {
            index: source.index(),
            joints,
            inverse_bindposes: bindings,
            mirror,
        }),
        matrices,
    ))
}

#[cfg(test)]
pub(super) fn decode(structure: Arc<GlbStructure>, cancel: &AtomicBool) -> Result<Arc<Document>, String> {
    decode_scene(structure, 0, cancel)
}

pub(super) fn decode_scene(
    structure: Arc<GlbStructure>,
    scene_index: usize,
    cancel: &AtomicBool,
) -> Result<Arc<Document>, String> {
    active(cancel)?;
    let source = structure.encode()?;
    let gltf = gltf::Gltf::from_slice(&source).map_err(|error| error.to_string())?;
    let doc = &gltf.document;
    // 按 glTF buffer 下标读取冻结数据，内嵌、data URI 和外链均使用同一版本。
    let buffers = structure.read_buffers()?;
    let scene = scene_nodes(doc, scene_index, cancel)?;
    let authored = structure.authoring_view(cancel)?;
    let author_parts = authored.parts();
    let original_meshes = (!author_parts.nodes.is_empty()).then(|| doc.meshes().collect::<Vec<_>>());
    let original_skins = (!author_parts.nodes.is_empty()).then(|| doc.skins().collect::<Vec<_>>());
    let mut surfaces = Vec::new();
    let mut rigid = Vec::new();
    let mut rigid_meshes = HashMap::new();
    let mut skin_morphs = HashMap::<(usize, usize), Arc<Targets>>::new();
    let mut skin_position_morph = false;
    let mut skins = BTreeMap::new();
    let mut triangles = Vec::new();
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = -minimum;
    for node in doc.nodes() {
        let Some(placement) = scene[node.index()] else { continue; };
        let Some(author_node) = authored.node(node.index())? else { continue; };
        let author = author_parts.nodes.get(&node.index());
        // 【功能设计】树、建模和调权用同一来源视图。每个有效作者节点的顶点只编辑一次；
        // 失效的节点和片段按实际标准 GLB 结构读取。
        let mesh = if author_node.partitioned {
            Some(author_node.mesh.and_then(|index| original_meshes.as_ref()?.get(index))
                .ok_or("已分组的原作者网格不存在")?.clone())
        } else {
            node.mesh()
        };
        let Some(mesh) = mesh else {
            continue;
        };
        let source_skin = if author_node.partitioned {
            Some(author_node.skin.and_then(|index| original_skins.as_ref()?.get(index))
                .ok_or("已分组的原作者蒙皮不存在")?.clone())
        } else {
            node.skin()
        };
        let matrix = placement.world;
        let skin = if let Some(skin) = source_skin {
            let index = skin.index();
            if !skins.contains_key(&index) {
                skins.insert(index, make_skin(skin, &scene, &buffers, cancel)?);
            }
            Some(&skins[&index])
        } else {
            None
        };
        let mut default_morph = None;
        for primitive in mesh.primitives() {
            active(cancel)?;
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                if skin.is_some() {
                    return Err("权重编辑只支持三角形蒙皮图元".into());
                }
                continue;
            }
            let position_count = primitive
                .get(&gltf::Semantic::Positions)
                .map_or(0, |accessor| accessor.count());
            // 空间索引以 u32 存储顶点身份；这是索引表示能力，不是人为模型规模门槛。
            if position_count == 0 || u32::try_from(position_count).is_err() {
                return Err("图元顶点数为空或超出可索引范围".into());
            }
            let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
            let positions: Vec<_> = reader
                .read_positions()
                .ok_or("GLB 位置数据不可读")?
                .collect();
            if positions.len() != position_count
                || positions
                    .iter()
                    .any(|point| !Vec3::from_array(*point).is_finite())
            {
                return Err("GLB 顶点位置无效".into());
            }
            let index_count = primitive
                .indices()
                .map_or(position_count, |indices| indices.count());
            if index_count % 3 != 0 || index_count == 0
                || triangles.len().checked_add(index_count / 3)
                    .is_none_or(|count| u32::try_from(count).is_err())
            {
                return Err("当前场景三角形索引不完整或超出可索引范围".into());
            }
            let indices: Vec<u32> = reader.read_indices().map_or_else(
                || (0..position_count as u32).collect(),
                |indices| indices.into_u32().collect(),
            );
            if indices.len() != index_count
                || indices
                    .iter()
                    .any(|&index| index as usize >= position_count)
            {
                return Err("GLB 图元索引越界".into());
            }
            if let Some((skin, matrices)) = skin {
                if primitive.attributes().any(|(kind, _)| {
                    matches!(
                        kind,
                        gltf::Semantic::Joints(1..) | gltf::Semantic::Weights(1..)
                    )
                }) {
                    return Err("此模型包含多组骨骼影响，当前不能编辑权重；源文件保持不变".into());
                }
                let weights: Arc<[VertexWeights]> = if let Some(author) = author {
                    let rows = *author.weights.get(&primitive.index()).ok_or("分组缺少原顶点权重")?;
                    author_rows(rows, skin.joints.len(), cancel)?
                } else {
                    let joints = reader.read_joints(0).ok_or("缺少 JOINTS_0")?.into_u16();
                    let weights = reader.read_weights(0).ok_or("缺少 WEIGHTS_0")?.into_f32();
                    joints.zip(weights).map(|(joints, weights)| {
                        checked(joints.map(usize::from), weights, skin.joints.len())
                            .ok_or("顶点蒙皮权重或关节索引无效")
                    }).collect::<Result<Vec<_>, _>>()?.into()
                };
                let morph = if primitive.morph_targets().len() == 0 {
                    None
                } else {
                    // 复用同一原图元的目标数据；权重默认值按实例节点分别解析。
                    if default_morph.is_none() {
                        default_morph = Some(structure.default_morph_weights(node.index(), mesh.index())?);
                    }
                    let key = (mesh.index(), primitive.index());
                    let targets = match skin_morphs.entry(key) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
                        std::collections::hash_map::Entry::Vacant(entry) => entry.insert(Arc::new(Targets::read(
                            &structure, &mesh, &primitive, &buffers, position_count, cancel,
                        )?)).clone(),
                    };
                    skin_position_morph |= targets.has_positions();
                    Some(targets)
                };
                let points = skin_points(&positions, &weights, matrices, morph.as_deref(),
                    morph.as_ref().and(default_morph.as_deref()), cancel)?;
                add_triangles(
                    &mut triangles,
                    &points,
                    &indices,
                    &mut minimum,
                    &mut maximum,
                    cancel,
                )?;
                let spatial = Points::new(points, &indices, cancel)?;
                let mut base = Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::RENDER_WORLD,
                );
                base.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
                base.insert_indices(Indices::U32(indices));
                if let Some(normals) = reader.read_normals() {
                    base.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.collect::<Vec<_>>());
                } else {
                    base.compute_normals();
                }
                if let Some(tangents) = reader.read_tangents() {
                    base.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents.collect::<Vec<_>>());
                }
                for (slot, attribute) in [(0, Mesh::ATTRIBUTE_UV_0), (1, Mesh::ATTRIBUTE_UV_1)] {
                    if let Some(uv) = reader.read_tex_coords(slot) {
                        base.insert_attribute(attribute, uv.into_f32().collect::<Vec<_>>());
                    }
                }
                if base.attribute(Mesh::ATTRIBUTE_TANGENT).is_none()
                    && base.attribute(Mesh::ATTRIBUTE_UV_0).is_some()
                {
                    let _ = base.generate_tangents();
                }
                if let Some(colors) = reader.read_colors(0) {
                    base.insert_attribute(
                        Mesh::ATTRIBUTE_COLOR,
                        colors.into_rgba_f32().collect::<Vec<_>>(),
                    );
                }
                surfaces.push(Surface {
                    info: SurfaceInfo {
                        node: node.index(),
                        mesh: mesh.index(),
                        primitive: primitive.index(),
                        name: mesh
                            .name()
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("Mesh {}", mesh.index())),
                        skin: skin.clone(),
                        original: weights,
                    },
                    points: spatial,
                    morph,
                    base,
                });
            } else {
                let key = (mesh.index(), primitive.index());
                let index = if let Some(&index) = rigid_meshes.get(&key) {
                    index
                } else {
                    // 权重遮挡和建模点线面读取同一份冻结形态，不再维护两套访问器解码。
                    let morphs = structure.primitive_position_morphs(mesh.index(), primitive.index(), cancel)?;
                    let index = rigid.len();
                    rigid.push(RigidSurface::new(mesh.index(), primitive.index(), positions, indices, morphs));
                    rigid_meshes.insert(key, index);
                    index
                };
                // 同一图元可由多个节点实例化；节点默认值优先于网格默认值，不能共用变形后的点。
                let shape = &rigid[index];
                if default_morph.is_none() && (!shape.morphs.is_empty() || node.weights().is_some() || mesh.weights().is_some()) {
                    default_morph = Some(structure.default_morph_weights(node.index(), mesh.index())?);
                }
                let points = shape.transformed_points(matrix, default_morph.as_deref(), cancel)?;
                add_triangles(
                    &mut triangles,
                    &points,
                    &shape.indices,
                    &mut minimum,
                    &mut maximum,
                    cancel,
                )?;
            }
        }
    }
    if surfaces.is_empty() {
        return Err("所选场景没有可编辑的蒙皮网格".into());
    }
    active(cancel)?;
    let occlusion = Occlusion::new(triangles, cancel)?;
    Ok(Arc::new(Document {
        fallback_reason: author_parts.fallback_reason.clone(),
        structure,
        surfaces,
        rigid,
        skin_position_morph,
        occlusion,
        extent: (maximum - minimum).max_element().max(0.0001),
    }))
}

fn add_triangles(
    triangles: &mut Vec<[Vec3; 3]>,
    points: &[Vec3],
    indices: &[u32],
    minimum: &mut Vec3,
    maximum: &mut Vec3,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for (index, &point) in points.iter().enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        if !point.is_finite() {
            return Err("蒙皮静置位置无效".into());
        }
        *minimum = minimum.min(point);
        *maximum = maximum.max(point);
    }
    for (index, face) in indices.chunks_exact(3).enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        triangles.push([
            points[face[0] as usize],
            points[face[1] as usize],
            points[face[2] as usize],
        ]);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// 一个 mesh 同时被不同 skin、相同 skin 和刚性节点引用；可选择带形态的刚性附件。
    pub(in crate::weights) fn shared_fixture(rigid_morph: bool) -> Vec<u8> {
        use serde_json::{Value, json};
        let original = super::super::file::tests::fixture(false, false);
        let (json_chunk, binary_chunk) = chunks(&original).unwrap();
        let mut json: Value = serde_json::from_slice(&original[json_chunk]).unwrap();
        let mut binary = original[binary_chunk].to_vec();
        let time_offset = binary.len();
        for value in [0.0_f32, 0.5, 1.0] { binary.extend(value.to_le_bytes()); }
        json["buffers"][0]["byteLength"] = json!(binary.len());
        json["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": time_offset, "byteLength": 12
        }));
        json["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": 4, "componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [1.0]
        }));
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"].as_array_mut().unwrap().push(primitive.clone());
        json["meshes"][0]["extras"] = json!({"shared": "保留"});
        json["skins"].as_array_mut().unwrap().push(json!({"joints": [2, 1]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "skin": 1, "translation": [4, 0, 0]}));
        let rigid_mesh = if rigid_morph {
            let mut rigid = primitive;
            rigid["attributes"].as_object_mut().unwrap().remove("JOINTS_0");
            rigid["attributes"].as_object_mut().unwrap().remove("WEIGHTS_0");
            rigid["targets"] = json!([{"POSITION": 0}]);
            json["meshes"].as_array_mut().unwrap().push(json!({"primitives": [rigid], "weights": [1.0]}));
            1
        } else { 0 };
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": rigid_mesh, "translation": [8, 0, 0]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "skin": 0, "translation": [12, 0, 0]}));
        json["scenes"][0]["nodes"].as_array_mut().unwrap().extend([json!(3), json!(4), json!(5)]);
        json["animations"] = json!([{"name": "关节动作", "samplers": [{"input": 4, "output": 0}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}]}]);
        let mut header = serde_json::to_vec(&json).unwrap();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(u32::try_from(28 + header.len() + binary.len()).unwrap().to_le_bytes());
        bytes.extend(u32::try_from(header.len()).unwrap().to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(header);
        bytes.extend(u32::try_from(binary.len()).unwrap().to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(binary);
        bytes
    }

    #[test]
    fn shared_mesh_uses_each_node_skin_and_preserves_other_instances_after_save() {
        let source = shared_fixture(false);
        let cancel = AtomicBool::new(false);
        let doc = decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
        assert_eq!(doc.surfaces.len(), 6);
        assert_eq!(doc.rigid.len(), 2);
        let target = doc.surfaces.iter().position(|part| (part.info.node, part.info.primitive) == (3, 1)).unwrap();
        let original = doc.surfaces.iter().position(|part| (part.info.node, part.info.primitive) == (0, 1)).unwrap();
        assert_eq!((doc.surfaces[target].info.mesh, doc.surfaces[target].info.skin.index), (0, 1));
        assert_eq!((doc.surfaces[original].info.mesh, doc.surfaces[original].info.skin.index), (0, 0));
        let mut drafts: Vec<_> = doc.surfaces.iter().map(|part| part.info.original.clone()).collect();
        let mut changed = drafts[target].to_vec();
        changed[0].weights = [0.7, 0.3, 0.0, 0.0];
        drafts[target] = changed.into();
        let saved = super::super::file::encode_bytes(&doc, &drafts, &cancel).unwrap();
        let reopened = decode(Arc::new(GlbStructure::from_bytes(&saved).unwrap()), &cancel).unwrap();
        let selected = reopened.surfaces.iter().find(|part| (part.info.node, part.info.primitive) == (3, 1)).unwrap();
        let other = reopened.surfaces.iter().find(|part| (part.info.node, part.info.primitive) == (0, 1)).unwrap();
        let same_skin = reopened.surfaces.iter().find(|part| (part.info.node, part.info.primitive) == (5, 1)).unwrap();
        assert_eq!(selected.info.original[0].weights, [0.7, 0.3, 0.0, 0.0]);
        assert_eq!(other.info.original[0].weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(same_skin.info.original[0].weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(reopened.rigid.len(), 2);
        let (before, _) = chunks(&source).unwrap();
        let (after, _) = chunks(&saved).unwrap();
        let before: serde_json::Value = serde_json::from_slice(&source[before]).unwrap();
        let after: serde_json::Value = serde_json::from_slice(&saved[after]).unwrap();
        assert_eq!(after["animations"], before["animations"]);
        assert_eq!(after["nodes"][4], before["nodes"][4], "刚性附件不得随目标节点重写");
        assert_eq!(after["nodes"][5], before["nodes"][5], "同一 skin 的其他节点不得被改写");
        assert_eq!(after["meshes"][0]["extras"], before["meshes"][0]["extras"]);
    }

    #[test]
    fn rigid_sparse_morph_uses_each_nodes_default_weights_and_rejects_invalid_count() {
        use serde_json::{Value, json};
        let source = shared_fixture(true);
        let (json_chunk, binary_chunk) = chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        let mut binary = source[binary_chunk].to_vec();
        let index_offset = binary.len();
        binary.push(1); // 只给第二个原始顶点指定位移，其他顶点由稀疏 accessor 补零。
        binary.resize(binary.len().next_multiple_of(4), 0);
        let value_offset = binary.len();
        for value in [3.0_f32, -1.0, 0.0] { binary.extend(value.to_le_bytes()); }
        let views = json["bufferViews"].as_array_mut().unwrap();
        let index_view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": index_offset, "byteLength": 1}));
        let value_view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": value_offset, "byteLength": 12}));
        let accessors = json["accessors"].as_array_mut().unwrap();
        let target = accessors.len();
        accessors.push(json!({"componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0.0, -1.0, 0.0], "max": [3.0, 0.0, 0.0], "sparse": {
            "count": 1, "indices": {"bufferView": index_view, "componentType": 5121},
            "values": {"bufferView": value_view}
        }}));
        json["meshes"][1]["primitives"][0]["targets"] = json!([{"POSITION": target}, {"NORMAL": 0}]);
        json["meshes"][1]["weights"] = json!([1.0, 0.0]);
        json["nodes"][4]["weights"] = json!([-0.5, 3.0]);
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 1, "translation": [12, 0, 0]}));
        json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(6));
        json["buffers"][0]["byteLength"] = json!(binary.len());
        let build = |json: &Value| {
            let mut header = serde_json::to_vec(json).unwrap();
            header.resize(header.len().next_multiple_of(4), b' ');
            let mut bytes = b"glTF".to_vec();
            bytes.extend(2_u32.to_le_bytes());
            bytes.extend(u32::try_from(28 + header.len() + binary.len()).unwrap().to_le_bytes());
            bytes.extend(u32::try_from(header.len()).unwrap().to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(header);
            bytes.extend(u32::try_from(binary.len()).unwrap().to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(&binary);
            bytes
        };
        let cancel = AtomicBool::new(false);
        let bytes = build(&json);
        let doc = decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
        assert_eq!(doc.rigid.len(), 1, "同一原图元只保存一份形态数据");
        let shape = &doc.rigid[0];
        assert_eq!(shape.morphs[0].as_ref().unwrap(), &vec![[0.0; 3], [3.0, -1.0, 0.0], [0.0; 3]]);
        assert!(shape.morphs[1].is_none(), "仅有法线的目标不改变位置");
        for (translation, weights) in [(Vec3::X * 8.0, [-0.5, 3.0]), (Vec3::X * 12.0, [1.0, 0.0])] {
            let points = shape.transformed_points(Mat4::from_translation(translation), Some(&weights), &cancel).unwrap();
            let center = (points[0] + points[1] + points[2]) / 3.0;
            let ray = Ray3d::new(center - Vec3::Z, Dir3::Z);
            assert!(!doc.occlusion.visible(ray, center + Vec3::Z, 0.001),
                "每个节点都应按自己的默认权重形成静置遮挡");
        }
        json["accessors"][target]["count"] = json!(2);
        let invalid = build(&json);
        assert!(decode(Arc::new(GlbStructure::from_bytes(&invalid).unwrap()), &cancel).is_err());
    }

    #[test]
    fn nearest_joint_parent_uses_hierarchy_instead_of_joint_order() {
        let scene = [None, Some(0), Some(1), Some(2), Some(3), None]
            .map(|parent| Some(SceneNode { world: Mat4::IDENTITY, parent }));
        let cancel = AtomicBool::new(false);
        assert_eq!(nearest_joint_parents(&scene, &[3, 0, 4, 5], &cancel).unwrap(),
            vec![Some(1), None, Some(0), None]);
    }

    #[test]
    fn nearest_joint_parent_handles_shared_deep_chain_and_cancellation() {
        let depth: usize = 20_000;
        let leaves: usize = 1_000;
        let mut scene: Vec<_> = (0..depth).map(|index| Some(SceneNode {
            world: Mat4::IDENTITY, parent: index.checked_sub(1),
        })).collect();
        scene.extend((0..leaves).map(|_| Some(SceneNode {
            world: Mat4::IDENTITY, parent: Some(depth - 1),
        })));
        let joint_nodes: Vec<_> = std::iter::once(0).chain(depth..depth + leaves).collect();
        let cancel = AtomicBool::new(false);
        let parents = nearest_joint_parents(&scene, &joint_nodes, &cancel).unwrap();
        assert_eq!(parents[0], None);
        assert!(parents[1..].iter().all(|parent| *parent == Some(0)));
        cancel.store(true, std::sync::atomic::Ordering::Release);
        assert!(nearest_joint_parents(&scene, &joint_nodes, &cancel).is_err());
    }
}
