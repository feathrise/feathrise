//! 从冻结草稿直接生成目标节点的显示图元。保留原实例的材质、贴图和姿态，不加载第二份场景。

use bevy::{
    camera::primitives::Aabb,
    gltf::{MorphTargetNames, PrimitiveMorphAttributesIter, gltf_ext::mesh::primitive_topology},
    mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues},
};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::geometry::{GeometryOperations, NodeGeometry};
use gltf::{Accessor, Semantic, accessor::{DataType::*, Dimensions::*}, mesh::util::ReadIndices};
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub(super) fn operations() -> GeometryOperations {
    GeometryOperations { decode }
}

/// 一次解码返回同一份显示网格及其包围盒。补法线时可能展开索引，必须按最终布局计算范围。
fn decode(structure: &GlbStructure, node: usize, unskinned: bool, cancel: &AtomicBool) -> Result<NodeGeometry, String> {
    let meshes = meshes(structure, node, unskinned, cancel)?;
    check(cancel)?;
    let bounds = bounds_from_meshes(&meshes, cancel)?;
    Ok(NodeGeometry { meshes, bounds })
}

fn meshes(structure: &GlbStructure, node: usize, unskinned: bool, cancel: &AtomicBool)
    -> Result<Vec<Mesh>, String> {
    check(cancel)?;
    let json = structure.json();
    let index = structure.node(node)?.mesh.ok_or("候选节点没有网格")?;
    let source = &json["meshes"][index];
    let (document, buffers) = geometry_document(structure, source)?;
    let mesh = document.meshes().next().ok_or("候选节点缺少网格")?;
    // 与 Bevy 一致，共享网格只要有一个蒙皮使用者就保留关节属性。基础姿态仅影响当前候选。
    let skinned = !unskinned && json["nodes"].as_array().is_some_and(|nodes| nodes.iter()
        .any(|node| node["mesh"].as_u64() == Some(index as u64) && node["skin"].is_u64()));
    let names = MorphTargetNames::deserialize(&source["extras"]).ok();
    mesh.primitives().map(|primitive| {
        check(cancel)?;
        let data = &source["primitives"][primitive.index()];
        if data.pointer("/extensions/KHR_draco_mesh_compression").is_some() {
            return Err("压缩网格无法直接生成预览图元".into());
        }
        let normal_map = data["material"].as_u64().is_some_and(|id|
            json["materials"][id as usize]["normalTexture"].is_object());
        validate(structure, &primitive, skinned, cancel)
            .and_then(|()| build(&primitive, &buffers, skinned, normal_map, names.as_ref(), cancel))
            .map_err(|error| format!("候选图元 {}：{error}", primitive.index()))
    }).collect()
}

/// 仅读取图元和访问器目录，不遍历作者拓扑 extras、动画、贴图或复制 data URI。
/// 缓冲使用当前版本的实际长度，原索引不变，所有顶点数据由下方 reader 直接借用。
fn geometry_document(structure: &GlbStructure, mesh: &Value) -> Result<(gltf::Document, Vec<Arc<[u8]>>), String> {
    let json = structure.json();
    let invalid = |error| format!("候选网格元数据无效：{error}");
    let mut primitives = Vec::<gltf::json::mesh::Primitive>::deserialize(&mesh["primitives"]).map_err(invalid)?;
    if primitives.is_empty() { return Err("候选网格没有图元".into()); }
    for primitive in &mut primitives {
        primitive.material = None; // 材质由当前显示实体持有，只有生成切线时才读原法线贴图标记。
    }
    structure.geometry_reader(gltf::json::Root {
        accessors: Vec::deserialize(&json["accessors"]).map_err(invalid)?,
        buffer_views: Vec::deserialize(&json["bufferViews"]).map_err(invalid)?,
        meshes: vec![gltf::json::Mesh { primitives, extensions: None, name: None, extras: None, weights: None }],
        ..Default::default()
    })
}

fn build(primitive: &gltf::Primitive, buffers: &[Arc<[u8]>], skinned: bool, normal_map: bool,
    names: Option<&MorphTargetNames>, cancel: &AtomicBool) -> Result<Mesh, String> {
    let topology = primitive_topology(primitive.mode()).map_err(|error| error.to_string())?;
    let mut mesh = Mesh::new(topology, Default::default());
    // Bevy 的 convert_attribute 需要独占 Vec<Vec<u8>>，这里以相同的 gltf 迭代器读取共享缓冲。
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Arc::as_ref));
    let positions = reader.read_positions().ok_or("无法读取顶点位置")?;
    let vertices = positions.len();
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, collect(positions, cancel)?);
    if let Some(values) = reader.read_normals() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, collect(values, cancel)?);
    }
    if let Some(values) = reader.read_tangents() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, collect(values, cancel)?);
    }
    for (set, attribute) in [(0, Mesh::ATTRIBUTE_UV_0), (1, Mesh::ATTRIBUTE_UV_1)] {
        if let Some(values) = reader.read_tex_coords(set) {
            mesh.insert_attribute(attribute, collect(values.into_f32(), cancel)?);
        }
    }
    if let Some(values) = reader.read_colors(0) {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, collect(values.into_rgba_f32(), cancel)?);
    }
    if skinned {
        if let Some(values) = reader.read_joints(0) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX,
                VertexAttributeValues::Uint16x4(collect(values.into_u16(), cancel)?));
        }
        if let Some(values) = reader.read_weights(0) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, collect(values.into_f32(), cancel)?);
        }
    }
    if let Some(values) = reader.read_indices() {
        let indices = match values {
            ReadIndices::U8(values) => Indices::U16(collect(values.map(u16::from), cancel)?),
            ReadIndices::U16(values) => Indices::U16(collect(values, cancel)?),
            ReadIndices::U32(values) => Indices::U32(collect(values, cancel)?),
        };
        if indices.iter().any(|i| i >= vertices) { return Err("顶点索引越界".into()); }
        mesh.insert_indices(indices);
    }
    if topology == PrimitiveTopology::TriangleList && !mesh.indices().map_or(vertices, Indices::len).is_multiple_of(3) {
        return Err("三角形顶点数无效".into());
    }
    let targets = reader.read_morph_targets();
    if targets.len() != 0 {
        mesh.set_morph_targets(collect(targets.flat_map(|(positions, normals, tangents)|
            PrimitiveMorphAttributesIter { convert_coordinates: false, positions, normals, tangents }), cancel)?);
        if let Some(names) = names { mesh.set_morph_target_names(names.target_names.clone()); }
    }
    // 保持与 Bevy 0.20 默认 GLB 加载器相同的补全顺序，避免正式网格接管时顶点布局改变。
    check(cancel)?;
    if topology == PrimitiveTopology::TriangleList && !mesh.contains_attribute(Mesh::ATTRIBUTE_NORMAL) {
        mesh.duplicate_vertices();
        mesh.compute_flat_normals();
    }
    if normal_map && !mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT) && mesh.contains_attribute(Mesh::ATTRIBUTE_NORMAL) {
        let _ = mesh.generate_tangents();
    }
    if skinned { let _ = mesh.generate_skinned_mesh_bounds(); }
    check(cancel)?;
    Ok(mesh)
}

/// gltf 的类型化 reader 假定语义与格式匹配，且不会验证每个属性与位置具有相同的顶点数。
fn validate(structure: &GlbStructure, primitive: &gltf::Primitive, skinned: bool, cancel: &AtomicBool)
    -> Result<(), String> {
    let validate_range = |attr: Accessor| {
        // gltf 1.4 的 SparseIter 用 u32 计数，且不检查乱序或越界的覆盖索引。
        if attr.sparse().is_some() && u32::try_from(attr.count()).is_err() {
            return Err("稀疏访问器超过 gltf 迭代器的计数范围".into());
        }
        structure.validate_vertex_accessor_cancellable(attr.index(), cancel)
    };
    let vertices = primitive.get(&Semantic::Positions).ok_or("缺少位置属性")?.count();
    for (semantic, attr) in primitive.attributes() {
        let format = (attr.data_type(), attr.dimensions(), attr.normalized());
        let valid = match semantic {
            Semantic::Positions | Semantic::Normals => format == (F32, Vec3, false),
            Semantic::Tangents => format == (F32, Vec4, false),
            Semantic::Colors(0) => matches!(format, (F32, Vec3 | Vec4, false) | (U8 | U16, Vec3 | Vec4, true)),
            Semantic::TexCoords(0 | 1) => matches!(format, (F32, Vec2, false) | (U8 | U16, Vec2, true)),
            Semantic::Joints(0) if skinned => matches!(format, (U8 | U16, Vec4, false)),
            Semantic::Weights(0) if skinned => matches!(format, (F32, Vec4, false) | (U8 | U16, Vec4, true)),
            _ => continue,
        };
        if !valid || attr.count() != vertices { return Err(format!("{} 的格式或数量无效", semantic.to_string())); }
        validate_range(attr)?;
    }
    if let Some(indices) = primitive.indices() {
        if !matches!(indices.data_type(), U8 | U16 | U32) || indices.dimensions() != Scalar || indices.normalized() {
            return Err("索引格式无效".into());
        }
        validate_range(indices)?;
    }
    for target in primitive.morph_targets() {
        for attr in [target.positions(), target.normals(), target.tangents()].into_iter().flatten() {
            if attr.data_type() != F32 || attr.dimensions() != Vec3 || attr.normalized() || attr.count() != vertices {
                return Err("形态目标的格式或数量无效".into());
            }
            validate_range(attr)?;
        }
    }
    Ok(())
}

fn collect<T>(values: impl Iterator<Item = T>, cancel: &AtomicBool) -> Result<Vec<T>, String> {
    let mut result = Vec::new();
    result.try_reserve_exact(values.size_hint().0).map_err(|error| format!("无法分配候选顶点数据：{error}"))?;
    for (index, value) in values.enumerate() {
        if index % 4096 == 0 { check(cancel)?; }
        result.push(value);
    }
    Ok(result)
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("网格候选已取消".into()) } else { Ok(()) }
}

/// 从实际显示顶点计算范围，避免重复解析访问器或在可见性系统首次使用时遍历整张网格。
fn bounds_from_meshes(meshes: &[Mesh], cancel: &AtomicBool) -> Result<Vec<Aabb>, String> {
    use bevy::math::Vec3;
    meshes.iter().map(|mesh| {
        let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else { return Err("候选图元缺少位置属性".into()); };
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (index, &position) in positions.iter().enumerate() {
            let position = Vec3::from_array(position);
            if index % 4096 == 0 { check(cancel)?; }
            if !position.is_finite() { return Err("候选顶点位置无效".into()); }
            min = min.min(position);
            max = max.max(position);
        }
        if !min.is_finite() || !max.is_finite() { return Err("候选图元没有有效顶点".into()); }
        Ok(Aabb::from_min_max(min, max))
    }).collect()
}
