//! 原生绑骨的 GLB 边界。只在后台解码求解需要的三角形，发布时保留原始顶点和贴图载荷。

use super::super::files::{active, mixamo_skin, verified_skin_sources};
use super::{
    Geometry, Joint, VertexSkin, append_indices, copy_joint_name, filled, joint_children,
    push_reserved, reserved, validate_joint_parents, vertex_end,
};
use bevy::prelude::{Mat3, Mat4, Quat, Vec3};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::{joint_palette::{AuthorOrder, author_order}, rigging::RigSelection};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::{BufWriter, Write},
    ops::Range,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const GLB_HEADER_BYTES: usize = 28; // 文件头、JSON 块头和 BIN 块头。
const SKIN_STRIDE: usize = 24; // 四个 u16 关节后接四个 f32 权重，保持四字节对齐。
const JSON: u32 = u32::from_le_bytes(*b"JSON");
const BIN: u32 = u32::from_le_bytes(*b"BIN\0");

#[path = "rigging_native_partition.rs"]
mod partition;
#[path = "rigging_blender_partition.rs"]
mod blender_partition;
pub(super) use blender_partition::finish_blender_skin;

struct MeshPart {
    node: usize,
    mesh: usize,
    world: Mat4,
    primitives: Vec<Range<usize>>,
}

impl MeshPart {
    fn weight_range(&self) -> Range<usize> {
        self.primitives[0].start..self.primitives.last().expect("网格图元已验证").end
    }
}

pub(super) struct GlbModel {
    pub geometry: Geometry,
    // 检测、拟合与编码共享同一份不可变来源，候选写出时复用原 BIN 字节。
    source: Arc<Vec<u8>>,
    document: Value,
    binary: Range<usize>,
    parts: Vec<MeshPart>,
    target_scenes: Vec<usize>,
    selected: bool,
}

pub(super) struct GlbOutput {
    source: Arc<Vec<u8>>,
    binary: Range<usize>,
    document: Vec<u8>,
    additions: Vec<u8>,
    partitioned_binary: Option<Arc<[u8]>>,
}

impl GlbOutput {
    fn assemble(
        source: Arc<Vec<u8>>,
        binary: Range<usize>,
        document: Value,
        additions: Vec<u8>,
        partitioned_binary: Option<Arc<[u8]>>,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        active(cancel)?;
        let mut document = serde_json::to_vec(&document)
            .map_err(|error| format!("编码蒙皮 GLB 元数据失败：{error}"))?;
        let padded = document.len().checked_add(3).map(|size| size & !3)
            .ok_or("GLB 元数据长度超出可表示范围")?;
        let output_binary = partitioned_binary.as_ref().map_or(binary.len() + additions.len(), |data| data.len());
        let file_len = GLB_HEADER_BYTES.checked_add(padded).and_then(|size| size.checked_add(output_binary))
            .and_then(|size| size.checked_add(source.len() - binary.end)).ok_or("蒙皮 GLB 长度超出可表示范围")?;
        u32::try_from(file_len).map_err(|_| "蒙皮 GLB 超出格式可表示的文件长度")?;
        document.try_reserve_exact(padded - document.len()).map_err(|error| format!("无法分配 GLB 元数据：{error}"))?;
        document.resize(padded, b' ');
        Ok(Self {
            source,
            binary,
            document,
            additions,
            partitioned_binary,
        })
    }

    pub(super) fn write(&self, path: &Path, cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| format!("创建蒙皮 GLB 暂存失败：{error}"))?;
        let mut output = BufWriter::new(file);
        self.write_to(&mut output, cancel)
    }

    pub(super) fn into_bytes(self, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let (binary, additions) = self.binary_segments();
        let length = GLB_HEADER_BYTES.checked_add(self.document.len())
            .and_then(|size| size.checked_add(binary.len()))
            .and_then(|size| size.checked_add(additions.len()))
            .and_then(|size| size.checked_add(self.source.len().checked_sub(self.binary.end)?))
            .ok_or("蒙皮 GLB 长度超出可表示范围")?;
        let mut output = Vec::new();
        output.try_reserve_exact(length).map_err(|error| format!("无法分配蒙皮 GLB 输出：{error}"))?;
        self.write_to(&mut output, cancel)?;
        Ok(output)
    }

    fn binary_segments(&self) -> (&[u8], &[u8]) {
        match &self.partitioned_binary {
            Some(binary) => (binary, &[]),
            None => (&self.source[self.binary.clone()], &self.additions),
        }
    }

    fn write_to(&self, output: &mut impl Write, cancel: &AtomicBool) -> Result<(), String> {
        let (binary, additions) = self.binary_segments();
        let binary_len = binary.len() + additions.len();
        let trailing = &self.source[self.binary.end..];
        let file_len = GLB_HEADER_BYTES + self.document.len() + binary_len + trailing.len();
        let header = |size: usize, kind: u32| {
            let mut header = [0; 8];
            header[..4].copy_from_slice(&(size as u32).to_le_bytes());
            header[4..].copy_from_slice(&kind.to_le_bytes());
            header
        };
        let glb_header = header(2, file_len as u32);
        let json_header = header(self.document.len(), JSON);
        let binary_header = header(binary_len, BIN);
        // 一个合法 BIN 块分段写出，原载荷与新权重无需合并成第二份完整文件。
        for segment in [
            b"glTF".as_slice(),
            &glb_header,
            &json_header,
            &self.document,
            &binary_header,
            binary,
            additions,
            trailing,
        ] {
            for chunk in segment.chunks(64 * 1024) {
                active(cancel)?;
                output
                    .write_all(chunk)
                    .map_err(|error| format!("写入蒙皮 GLB 失败：{error}"))?;
            }
        }
        active(cancel)?;
        output
            .flush()
            .map_err(|error| format!("完成蒙皮 GLB 写入失败：{error}"))
    }
}

fn list<'a>(object: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match object.get(key) {
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("GLB 的 {key} 必须是数组")),
        None => Ok(&[]),
    }
}

fn index(value: &Value) -> Result<usize, String> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| "GLB 索引或长度无效".to_owned())
}

fn index_or(value: &Value, key: &str, default: usize) -> Result<usize, String> {
    value.get(key).map_or(Ok(default), index)
}

fn le_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let data = bytes.get(offset..offset + 4).ok_or("GLB 块头被截断")?;
    Ok(u32::from_le_bytes(data.try_into().unwrap()))
}

fn chunk(bytes: &[u8], offset: usize) -> Result<(u32, Range<usize>), String> {
    let len = le_u32(bytes, offset)? as usize;
    let kind = le_u32(bytes, offset + 4)?;
    let start = offset + 8;
    let end = start.checked_add(len).ok_or("GLB 块长度溢出")?;
    if len % 4 != 0 || end > bytes.len() {
        return Err("GLB 块长度超出文件或未四字节对齐".into());
    }
    Ok((kind, start..end))
}

fn container(bytes: &[u8], cancel: &AtomicBool) -> Result<(Value, Range<usize>), String> {
    if bytes.len() < GLB_HEADER_BYTES
        || !bytes.starts_with(b"glTF")
        || le_u32(bytes, 4)? != 2
        || le_u32(bytes, 8)? as usize != bytes.len()
    {
        return Err("模型必须是完整 glTF 2.0 GLB".into());
    }
    let (kind, metadata) = chunk(bytes, 12)?;
    if kind != JSON || metadata.is_empty() {
        return Err("GLB 首块必须是非空 JSON".into());
    }
    let (kind, binary) = chunk(bytes, metadata.end)?;
    if kind != BIN {
        return Err("模型缺少内嵌 BIN 块".into());
    }
    let mut offset = binary.end;
    while offset < bytes.len() {
        active(cancel)?;
        let (kind, extra) = chunk(bytes, offset)?;
        if matches!(kind, JSON | BIN) {
            return Err("GLB 包含重复的 JSON 或 BIN 块".into());
        }
        offset = extra.end; // 未知块不参与解码，写回时保留原字节。
    }
    let document: Value = serde_json::from_slice(&bytes[metadata])
        .map_err(|error| format!("解析模型 GLB 元数据失败：{error}"))?;
    Ok((document, binary))
}

fn components<const N: usize>(
    node: &Value,
    key: &str,
    default: [f32; N],
) -> Result<[f32; N], String> {
    let Some(value) = node.get(key) else {
        return Ok(default);
    };
    let values = value
        .as_array()
        .filter(|values| values.len() == N)
        .ok_or_else(|| format!("GLB 节点 {key} 维数无效"))?;
    let mut result = [0.0; N];
    for (output, input) in result.iter_mut().zip(values) {
        *output = input.as_f64().ok_or("GLB 节点变换不是数字")? as f32;
        if !output.is_finite() {
            return Err("GLB 节点变换含无效数字".into());
        }
    }
    Ok(result)
}

fn normalized_rotation(value: Quat) -> Result<Quat, String> {
    let length = value.length_squared();
    if !length.is_finite() || length <= 1e-12 {
        return Err("GLB 骨架或节点旋转无效".into());
    }
    Ok(value.normalize())
}

fn local_matrix(node: &Value) -> Result<Mat4, String> {
    if node.get("matrix").is_some() {
        if ["translation", "rotation", "scale"]
            .iter()
            .any(|key| node.get(*key).is_some())
        {
            return Err("GLB 节点不能同时声明矩阵和局部 TRS".into());
        }
        let matrix =
            Mat4::from_cols_array(&components(node, "matrix", Mat4::IDENTITY.to_cols_array())?);
        if [
            matrix.x_axis.w,
            matrix.y_axis.w,
            matrix.z_axis.w,
            matrix.w_axis.w,
        ] != [0.0, 0.0, 0.0, 1.0]
        {
            return Err("GLB 节点矩阵必须是仿射变换".into());
        }
        return Ok(matrix);
    }
    Ok(Mat4::from_scale_rotation_translation(
        Vec3::from_array(components(node, "scale", [1.0; 3])?),
        normalized_rotation(Quat::from_array(components(
            node,
            "rotation",
            Quat::IDENTITY.to_array(),
        )?))?,
        Vec3::from_array(components(node, "translation", [0.0; 3])?),
    ))
}

struct NodeGraph {
    parents: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    world: Vec<Mat4>,
}

impl NodeGraph {
    fn parse(nodes: &[Value], cancel: &AtomicBool) -> Result<Self, String> {
        if nodes.is_empty() {
            return Err("GLB 必须包含节点".into());
        }
        let mut parents = filled(nodes.len(), None, "无法分配 GLB 节点父级表", cancel)?;
        let mut children = reserved(nodes.len(), "无法分配 GLB 节点子级表")?;
        for (parent, node) in nodes.iter().enumerate() {
            active(cancel)?;
            if !node.is_object() {
                return Err("GLB 节点元数据不是对象".into());
            }
            let child_nodes = list(node, "children")?;
            let mut edges = reserved(child_nodes.len(), "无法分配 GLB 子节点索引")?;
            for child in child_nodes {
                active(cancel)?;
                let child = index(child)?;
                let slot = parents.get_mut(child).ok_or("GLB 子节点索引越界")?;
                if slot.replace(parent).is_some() {
                    return Err("GLB 节点包含重复子节点或多个父级".into());
                }
                edges.push(child);
            }
            children.push(edges);
        }
        let mut stack = Vec::new();
        for (node, parent) in parents.iter().enumerate() {
            active(cancel)?;
            if parent.is_none() {
                push_reserved(&mut stack, node, "无法分配 GLB 根节点索引")?;
            }
        }
        let mut world = filled(nodes.len(), Mat4::IDENTITY, "无法分配 GLB 节点变换表", cancel)?;
        let mut visited = 0;
        while let Some(node) = stack.pop() {
            active(cancel)?;
            let matrix = parents[node].map_or(Mat4::IDENTITY, |parent| world[parent])
                * local_matrix(&nodes[node])?;
            if !matrix.is_finite() {
                return Err("GLB 场景变换超出可表示范围".into());
            }
            world[node] = matrix;
            visited += 1;
            append_indices(&mut stack, &children[node], cancel)?;
        }
        if visited != nodes.len() {
            return Err("GLB 节点层级包含循环".into());
        }
        Ok(Self {
            parents,
            children,
            world,
        })
    }

    fn scene_nodes(
        &self,
        scenes: &[Value],
        selected_scene: usize,
        selected_roots: Option<&HashSet<usize>>,
        cancel: &AtomicBool,
    ) -> Result<(Vec<bool>, Vec<usize>), String> {
        if selected_scene >= scenes.len() {
            return Err("模型中不存在所选场景".into());
        }
        let mut reachable = filled(self.parents.len(), false, "无法分配 GLB 场景可达节点表", cancel)?;
        let mut target_scenes = Vec::new();
        for (scene, document) in scenes.iter().enumerate() {
            active(cancel)?;
            if !document.is_object() {
                return Err("GLB 场景元数据不是对象".into());
            }
            let mut roots = HashSet::new();
            let scene_roots = list(document, "nodes")?;
            roots.try_reserve(scene_roots.len()).map_err(|_| "无法分配 GLB 场景根节点索引")?;
            for node in scene_roots {
                active(cancel)?;
                let node = index(node)?;
                if self.parents.get(node) != Some(&None) || !roots.insert(node) {
                    return Err("GLB 场景包含重复或非法的根节点".into());
                }
            }
            if selected_roots.is_none_or(|selected| !selected.is_disjoint(&roots)) {
                push_reserved(&mut target_scenes, scene, "无法分配 GLB 骨架目标场景")?;
            }
            if scene == selected_scene {
                let mut stack = reserved(roots.len(), "无法分配 GLB 场景遍历索引")?;
                for root in roots {
                    active(cancel)?;
                    stack.push(root);
                }
                while let Some(node) = stack.pop() {
                    active(cancel)?;
                    reachable[node] = true;
                    append_indices(&mut stack, &self.children[node], cancel)?;
                }
            }
        }
        Ok((reachable, target_scenes))
    }
}

struct Elements<'a> {
    bytes: &'a [u8],
    count: usize,
    stride: usize,
    width: usize,
}

impl Elements<'_> {
    fn at(&self, index: usize) -> &[u8] {
        let offset = index * self.stride;
        &self.bytes[offset..offset + self.width]
    }

    fn index_at(&self, index: usize) -> u32 {
        match self.at(index) {
            [a] => u32::from(*a),
            [a, b] => u32::from(u16::from_le_bytes([*a, *b])),
            [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]),
            _ => unreachable!("三角索引访问器宽度已经验证"),
        }
    }
}

fn elements<'a>(
    doc: &Value,
    binary: &'a [u8],
    accessor: &Value,
    component: usize,
    width: usize,
) -> Result<Elements<'a>, String> {
    if accessor.get("sparse").is_some()
        || accessor
            .get("normalized")
            .is_some_and(|v| v != &Value::Bool(false))
    {
        return Err("原生绑骨暂不接受稀疏或归一化 POSITION/索引".into());
    }
    let view = list(doc, "bufferViews")?
        .get(index(&accessor["bufferView"])?)
        .ok_or("GLB 访问器的 bufferView 越界")?;
    if ["EXT_meshopt_compression", "KHR_meshopt_compression"]
        .iter()
        .any(|extension| view["extensions"].get(*extension).is_some())
    {
        return Err("原生绑骨暂不接受 Meshopt 压缩几何".into());
    }
    if index(&view["buffer"])? != 0 {
        return Err("绑骨几何必须位于 GLB 内嵌 buffer 0".into());
    }
    let start = index_or(view, "byteOffset", 0)?;
    let length = index(&view["byteLength"])?;
    let offset = index_or(accessor, "byteOffset", 0)?;
    let stride = index_or(view, "byteStride", width)?;
    let count = index(&accessor["count"])?;
    let aligned = start % component == 0 && offset % component == 0;
    if stride < width || stride > 252 || stride % component != 0 || !aligned || count == 0 {
        return Err("GLB 访问器长度、步幅或对齐无效".into());
    }
    let extent = (count - 1)
        .checked_mul(stride)
        .and_then(|length| length.checked_add(width))
        .and_then(|length| offset.checked_add(length))
        .ok_or("GLB 访问器长度溢出")?;
    let end = start.checked_add(length).ok_or("GLB bufferView 长度溢出")?;
    let bytes = binary
        .get(start..end)
        .and_then(|view| view.get(offset..extent))
        .ok_or("GLB 访问器超出内嵌数据边界")?;
    Ok(Elements {
        bytes,
        count,
        stride,
        width,
    })
}

fn primitive_indices<'a>(doc: &Value, binary: &'a [u8], primitive: &Value) -> Result<Option<Elements<'a>>, String> {
    let Some(value) = primitive.get("indices") else { return Ok(None); };
    let accessor = list(doc, "accessors")?.get(index(value)?).ok_or("GLB 网格索引访问器越界")?;
    let size = match index(&accessor["componentType"])? {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => return Err("GLB 三角索引必须是 u8、u16 或 u32".into()),
    };
    if accessor["type"] != "SCALAR" {
        return Err("GLB 三角索引必须是 SCALAR".into());
    }
    Ok(Some(elements(doc, binary, accessor, size, size)?))
}

fn primitive_geometry(
    doc: &Value,
    binary: &[u8],
    primitive: &Value,
    world: Mat4,
    geometry: &mut Geometry,
    encodable_vertices: usize,
    cancel: &AtomicBool,
) -> Result<Range<usize>, String> {
    active(cancel)?;
    if !primitive.is_object()
        || !list(primitive, "targets")?.is_empty()
        || primitive["extensions"]
            .get("KHR_draco_mesh_compression")
            .is_some()
    {
        return Err("请选择无形态键、无 Draco 压缩的普通 GLB 网格".into());
    }
    let attributes = primitive["attributes"]
        .as_object()
        .ok_or("GLB 网格缺少顶点属性")?;
    if attributes
        .keys()
        .any(|name| name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_"))
    {
        return Err("原模型已经包含顶点蒙皮属性".into());
    }
    let accessors = list(doc, "accessors")?;
    let accessor = |value: &Value| -> Result<&Value, String> {
        accessors
            .get(index(value)?)
            .ok_or_else(|| "GLB 网格访问器索引越界".to_owned())
    };
    let position = accessor(attributes.get("POSITION").ok_or("GLB 网格缺少 POSITION")?)?;
    if position["componentType"] != 5126 || position["type"] != "VEC3" {
        return Err("原生绑骨需要普通 FLOAT VEC3 顶点坐标".into());
    }
    let positions = elements(doc, binary, position, 4, 12)?;
    let start = geometry.vertices.len();
    let end = vertex_end(start, positions.count)?;
    if end > encodable_vertices {
        return Err("原始载荷与新增顶点权重已超出 GLB 可表示的文件长度".into());
    }
    let indices = primitive_indices(doc, binary, primitive)?;
    let count = indices
        .as_ref()
        .map_or(positions.count, |indices| indices.count);
    let mode = index_or(primitive, "mode", 4)?;
    let triangles = match mode {
        4 if count >= 3 && count % 3 == 0 => count / 3,
        5 | 6 if count >= 3 => count - 2,
        _ => return Err("绑骨网格必须使用有效的三角形、三角带或三角扇".into()),
    };
    geometry.vertices.try_reserve(positions.count)
        .map_err(|_| "无法分配原生绑骨顶点缓冲")?;
    geometry.triangles.try_reserve(triangles)
        .map_err(|_| "无法分配原生绑骨三角形缓冲")?;
    let mirrored = world.determinant() < 0.0;
    for vertex in 0..positions.count {
        if vertex % 4096 == 0 {
            active(cancel)?;
        }
        let bytes = positions.at(vertex);
        let point = Vec3::from_array(std::array::from_fn(|i| {
            f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        }));
        let point = world.transform_point3(point);
        if !point.is_finite() {
            return Err("模型包含非有限顶点或超出范围的世界坐标".into());
        }
        geometry.vertices.push(point);
    }
    let vertex = |offset: usize| -> Result<u32, String> {
        let value = indices.as_ref().map_or(offset as u32, |indices| indices.index_at(offset));
        if value as usize >= positions.count {
            return Err("GLB 三角索引超出对应顶点范围".into());
        }
        // vertex_end 已校验整段范围，局部索引也已校验，此处相加不会占用哨兵或截断。
        Ok(start as u32 + value)
    };
    for triangle in 0..triangles {
        if triangle % 4096 == 0 {
            active(cancel)?;
        }
        let [a, b, c] = match mode {
            4 => [triangle * 3, triangle * 3 + 1, triangle * 3 + 2],
            5 if triangle % 2 == 1 => [triangle + 1, triangle, triangle + 2],
            5 => [triangle, triangle + 1, triangle + 2],
            _ => [0, triangle + 1, triangle + 2],
        };
        let mut indices = [vertex(a)?, vertex(b)?, vertex(c)?];
        if mirrored {
            indices.swap(1, 2);
        }
        geometry.triangles.push(indices);
    }
    Ok(start..end)
}

#[cfg(test)]
pub(super) fn decode(bytes: Vec<u8>, cancel: &AtomicBool) -> Result<GlbModel, String> {
    decode_selection(bytes, None, cancel)
}

pub(super) fn decode_selection(
    bytes: impl Into<Arc<Vec<u8>>>,
    selection: Option<&RigSelection>,
    cancel: &AtomicBool,
) -> Result<GlbModel, String> {
    active(cancel)?;
    let bytes = bytes.into();
    let (document, binary) = container(&bytes, cancel)?;
    if document.pointer("/asset/version").and_then(Value::as_str) != Some("2.0")
        || (selection.is_none()
            && (!list(&document, "animations")?.is_empty()
                || !list(&document, "skins")?.is_empty()))
    {
        return Err("请选择无骨架、无动画的 glTF 2.0 模型".into());
    }
    let unsupported = |extension: &Value| {
        extension.as_str().is_some_and(|name| {
            matches!(
                name,
                "KHR_draco_mesh_compression"
                    | "EXT_meshopt_compression"
                    | "KHR_meshopt_compression"
                    | "EXT_mesh_gpu_instancing"
            )
        })
    };
    for field in ["extensionsUsed", "extensionsRequired"] {
        if selection.is_none() && list(&document, field)?.iter().any(unsupported) {
            return Err("原生绑骨暂不接受压缩几何或 GPU 实例网格，请先导出普通 GLB".into());
        }
    }
    let [buffer] = list(&document, "buffers")? else {
        return Err("模型必须只有一个内嵌 BIN 缓冲区".into());
    };
    let length = index(&buffer["byteLength"])?;
    if buffer.get("uri").is_some()
        || length > binary.len()
        || binary.len() - length > 3
        || list(&document, "images")?.iter().any(|image| {
            image
                .get("uri")
                .is_some_and(|uri| !uri.as_str().is_some_and(|uri| uri.starts_with("data:")))
        })
    {
        return Err("请选择贴图及几何均已打包的完整 GLB".into());
    }
    let nodes = list(&document, "nodes")?;
    let meshes = list(&document, "meshes")?;
    let graph = NodeGraph::parse(nodes, cancel)?;
    let (selected, roots) = if let Some(selection) = selection {
        if selection.nodes.is_empty() {
            return Err("绑骨选区为空".into());
        }
        let mut selected = HashSet::new();
        selected.try_reserve(selection.nodes.len()).map_err(|_| "无法分配绑骨选区索引")?;
        let mut ancestors = HashSet::new();
        let mut roots = HashSet::new();
        for &node in &selection.nodes {
            active(cancel)?;
            if !selected.insert(node) {
                return Err("绑骨选区包含重复节点".into());
            }
            if nodes.get(node).is_none_or(|node| node.get("mesh").is_none()) {
                return Err("绑骨选区包含无效或非网格节点".into());
            }
            // 同一条祖先链只访问一次，同时记录在哪些场景根下需要挂接骨架。
            let mut current = Some(node);
            while let Some(node) = current {
                active(cancel)?;
                if ancestors.contains(&node) {
                    break;
                }
                ancestors.try_reserve(1).map_err(|_| "无法分配绑骨选区的祖先索引")?;
                ancestors.insert(node);
                current = graph.parents[node];
                if current.is_none() {
                    roots.try_reserve(1).map_err(|_| "无法分配绑骨选区的根节点索引")?;
                    roots.insert(node);
                }
            }
        }
        // 骨架作为场景根节点生成；已有动画若驱动目标或其父级，静止逆绑定不足以保持动画行为。
        for animation in list(&document, "animations")? {
            active(cancel)?;
            for channel in list(animation, "channels")? {
                active(cancel)?;
                let target = &channel["target"];
                if target["extensions"].get("KHR_animation_pointer").is_some()
                    || target.get("node").map(index).transpose()?.is_some_and(|node| ancestors.contains(&node))
                {
                    return Err("所选网格或其父级已有动画，暂不能安全地原位绑骨".into());
                }
            }
        }
        (Some(selected), Some(roots))
    } else {
        (None, None)
    };
    let (reachable, target_scenes) = graph.scene_nodes(
        list(&document, "scenes")?,
        selection.map_or(0, |selection| selection.scene),
        roots.as_ref(),
        cancel,
    )?;
    if selected.as_ref().is_some_and(|selected| selected.iter().any(|&node| !reachable[node])) {
        return Err("绑骨选区包含所选场景不可达的节点".into());
    }
    let mut geometry = Geometry {
        vertices: Vec::new(),
        triangles: Vec::new(),
        parts: Vec::new(),
    };
    let mut parts = Vec::new();
    let mut seen = filled(meshes.len(), false, "无法分配绑骨网格引用索引", cancel)?;
    // 二进制块及尾部块需要原样保留，扣除它们与块头后，每个展开顶点至少占用一条权重记录。
    let base_len = GLB_HEADER_BYTES + (bytes.len() - binary.start);
    let encodable_vertices = (u32::MAX as usize - base_len) / SKIN_STRIDE;
    // 在同一个可取消后台任务内按原顺序处理所有网格实例，逐图元验证索引及载荷范围。
    for (node_index, node) in nodes.iter().enumerate() {
        active(cancel)?;
        if selected.as_ref().is_some_and(|selected| !selected.contains(&node_index)) {
            continue;
        }
        if node.get("skin").is_some() || node.get("weights").is_some() {
            return Err("原模型必须没有蒙皮或形态键".into());
        }
        let Some(mesh) = node.get("mesh") else {
            continue;
        };
        if !reachable[node_index] || node["extensions"].get("EXT_mesh_gpu_instancing").is_some() {
            return Err("仅支持 Scene0 可达的普通网格节点".into());
        }
        let mesh = index(mesh)?;
        let mesh_document = meshes
            .get(mesh)
            .filter(|mesh| mesh.is_object())
            .ok_or("GLB 网格索引越界")?;
        let primitives = list(mesh_document, "primitives")?;
        if primitives.is_empty() || mesh_document.get("weights").is_some() {
            return Err("GLB 网格缺少 primitive 或包含形态键".into());
        }
        let world = graph.world[node_index];
        let determinant = world.determinant();
        if !determinant.is_finite() || determinant == 0.0 {
            return Err("网格节点世界变换退化，无法保持原模型姿态".into());
        }
        seen[mesh] = true;
        let start = geometry.vertices.len();
        let mut ranges = reserved(primitives.len(), "无法分配绑骨图元的顶点范围")?;
        for primitive in primitives {
            ranges.push(primitive_geometry(
                &document,
                &bytes[binary.start..binary.start + length],
                primitive,
                world,
                &mut geometry,
                encodable_vertices,
                cancel,
            )?);
        }
        let range = start..geometry.vertices.len();
        push_reserved(&mut geometry.parts, range, "无法分配绑骨网格的顶点范围")?;
        push_reserved(
            &mut parts,
            MeshPart {
                node: node_index,
                mesh,
                world,
                primitives: ranges,
            },
            "无法分配绑骨网格实例",
        )?;
    }
    if parts.is_empty() || (selection.is_none() && seen.contains(&false)) {
        return Err("模型必须包含 Scene0 网格，所有网格定义均须由该场景引用".into());
    }
    Ok(GlbModel {
        geometry,
        source: bytes,
        document,
        binary,
        parts,
        target_scenes,
        selected: selection.is_some(),
    })
}

fn rigid_basis(world: Mat4) -> Result<Quat, String> {
    let axes = [
        world.x_axis.truncate(),
        world.y_axis.truncate(),
        world.z_axis.truncate(),
    ];
    let lengths = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length());
    let maximum = lengths.max_element();
    if !lengths.is_finite()
        || lengths.min_element() <= 1e-8
        || maximum - lengths.min_element() > maximum * 0.001
    {
        return Err("参考骨架含非等比或退化缩放，请先整理参考 GLB".into());
    }
    let basis = Mat3::from_cols(
        axes[0] / lengths.x,
        axes[1] / lengths.y,
        axes[2] / lengths.z,
    );
    if (basis.determinant() - 1.0).abs() > 0.001
        || basis.x_axis.dot(basis.y_axis).abs() > 0.001
        || basis.y_axis.dot(basis.z_axis).abs() > 0.001
        || basis.z_axis.dot(basis.x_axis).abs() > 0.001
    {
        return Err("参考骨架含镜像或剪切坐标轴，请先整理参考 GLB".into());
    }
    normalized_rotation(Quat::from_mat3(&basis))
}

pub(super) fn reference(metadata: &Value, cancel: &AtomicBool) -> Result<Vec<Joint>, String> {
    active(cancel)?;
    if metadata.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
        return Err("人形参考骨架需要 glTF 2.0 GLB".into());
    }
    let (skin, _) = mixamo_skin(metadata).ok_or("所选 GLB 缺少可用的 Mixamo 人形参考骨架")?;
    let nodes = list(metadata, "nodes")?;
    let graph = NodeGraph::parse(nodes, cancel)?;
    let skin_joints = list(skin, "joints")?;
    let mut joint_nodes = reserved(skin_joints.len(), "无法分配参考骨架节点索引")?;
    let mut joint_by_node = filled(nodes.len(), None, "无法分配参考骨架关节索引", cancel)?;
    for (joint, node) in skin_joints.iter().enumerate() {
        active(cancel)?;
        let node = index(node)?;
        let slot = joint_by_node.get_mut(node).ok_or("参考骨架节点索引越界")?;
        *slot = Some(joint);
        joint_nodes.push(node);
    }
    let mut result = reserved(joint_nodes.len(), "无法分配参考骨架关节")?;
    for node in joint_nodes {
        active(cancel)?;
        let parent = graph.parents[node];
        let joint_parent = parent.and_then(|parent| joint_by_node[parent]);
        if joint_parent.is_none() {
            let mut ancestor = parent;
            while let Some(parent) = ancestor {
                active(cancel)?;
                if joint_by_node[parent].is_some()
                    || nodes[parent]["name"]
                        .as_str()
                        .is_some_and(|name| name.starts_with("mixamorig:"))
                {
                    return Err("参考骨架的关节之间包含未纳入蒙皮的中间节点".into());
                }
                ancestor = graph.parents[parent];
            }
        }
        let world = graph.world[node];
        let name = nodes[node]["name"].as_str().ok_or("参考骨架关节名称无效")?;
        result.push(Joint {
            name: copy_joint_name(name)?,
            parent: joint_parent,
            position: world.w_axis.truncate(),
            rotation: rigid_basis(world)?,
        });
    }
    Ok(result)
}

fn push(document: &mut Value, array: &str, value: Value) -> Result<usize, String> {
    let values = document
        .as_object_mut()
        .ok_or("GLB 元数据不是对象")?
        .entry(array)
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| format!("GLB 的 {array} 必须是数组"))?;
    let index = values.len();
    push_reserved(values, value, "无法扩容 GLB 元数据数组")?;
    Ok(index)
}

fn joint_indices_value(
    indices: impl ExactSizeIterator<Item = usize>,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    let mut values = reserved(indices.len(), "无法分配 GLB 骨架的关节引用")?;
    for index in indices {
        active(cancel)?;
        values.push(Value::from(index));
    }
    Ok(Value::Array(values))
}

/// 新 skin 可重排关节列表；先放实际影响关节，再保留其他关节及相同顺序的逆绑定。
fn output_palette(weights: &[VertexSkin], joints: usize, cancel: &AtomicBool) -> Result<AuthorOrder, String> {
    author_order(joints, weights.len(), 4, cancel, |vertex, slot| {
        weights.get(vertex).map(|row| (row.joints[slot], row.weights[slot]))
    })
}
fn encode_skin<const NORMALIZE: bool>(
    weights: &[VertexSkin],
    joints: usize,
    slots: Option<&[usize]>,
    output: &mut Vec<u8>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for (vertex, skin) in weights.iter().enumerate() {
        if vertex % 4096 == 0 {
            active(cancel)?;
        }
        let mut sum = 0.0;
        for (slot, (&joint, &weight)) in skin.joints.iter().zip(&skin.weights).enumerate() {
            if joint >= joints
                || !weight.is_finite()
                || weight < 0.0
                || (weight > 0.0
                    && (0..slot).any(|i| skin.joints[i] == joint && skin.weights[i] > 0.0))
            {
                return Err("顶点蒙皮包含越界关节、重复影响或无效权重".into());
            }
            sum += weight;
            let slot = slots.map_or(joint, |slots| slots[joint]);
            let slot = match u16::try_from(slot) {
                Ok(slot) => slot,
                Err(_) if weight == 0.0 => 0, // 着色器仍会读取零权重槽，指向有效关节。
                Err(_) => return Err("顶点影响超出单个 skin 的 JOINTS_0 可编码范围".into()),
            };
            output.extend(slot.to_le_bytes());
        }
        if !sum.is_finite() || (sum - 1.0_f32).abs() > 0.002 {
            return Err("有顶点缺少有效的归一化权重".into());
        }
        // 原生求权仍按总和归一化。Blender 已按官方 f32 路径归一化，直接保留导出精度。
        let divisor = if NORMALIZE { sum } else { 1.0 };
        for weight in skin.weights {
            output.extend((weight / divisor).to_le_bytes());
        }
    }
    Ok(())
}

fn palette_slots(palette: &AuthorOrder) -> Option<&[usize]> {
    match palette {
        AuthorOrder::Reordered { slot, .. } => Some(slot),
        _ => None,
    }
}

fn append_vertex_skin<const NORMALIZE: bool>(
    document: &mut Value, weights: &[VertexSkin], joints: usize, palette: &AuthorOrder,
    additions: &mut Vec<u8>, base_len: usize, cancel: &AtomicBool,
) -> Result<usize, String> {
    let start = additions.len();
    encode_skin::<NORMALIZE>(weights, joints, palette_slots(palette), additions, cancel)?;
    push(document, "bufferViews", json!({
        "buffer":0, "byteOffset":base_len + start, "byteLength":additions.len() - start,
        "byteStride":SKIN_STRIDE, "target":34962
    }))
}

fn append_skin_attributes(
    document: &mut Value,
    part: &MeshPart,
    view: usize,
    first_vertex: usize,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    // 原生及 Blender 绑骨在此追加普通蒙皮属性，须与建模器共用修改器基础网格保护。
    GlbStructure::check_mesh_modifier_write(&document["meshes"][part.mesh])?;
    let mut mesh = document["meshes"][part.mesh].clone();
    let primitives = mesh["primitives"].as_array_mut().ok_or("网格没有图元列表")?;
    if primitives.len() != part.primitives.len() {
        return Err("顶点蒙皮图元与原网格不匹配".into());
    }
    for (primitive, range) in primitives.iter_mut().zip(&part.primitives) {
        active(cancel)?;
        let offset = (range.start - first_vertex) * SKIN_STRIDE;
        let (joint_accessor, weight_accessor) = (
            push(
                document, "accessors", json!({
                    "bufferView":view, "byteOffset":offset, "componentType":5123,
                    "count":range.len(), "type":"VEC4"
                }),
            )?,
            push(
                document, "accessors", json!({
                    "bufferView":view, "byteOffset":offset + 8, "componentType":5126,
                    "count":range.len(), "type":"VEC4"
                }),
            )?,
        );
        primitive["attributes"]["JOINTS_0"] = json!(joint_accessor);
        primitive["attributes"]["WEIGHTS_0"] = json!(weight_accessor);
    }
    Ok(mesh)
}

fn append_bind_accessor(
    document: &mut Value, byte_offset: usize, joint_count: usize,
) -> Result<usize, String> {
    let byte_length = joint_count.checked_mul(64).ok_or("逆绑定载荷长度溢出")?;
    let view = push(document, "bufferViews", json!({
        "buffer":0, "byteOffset":byte_offset, "byteLength":byte_length
    }))?;
    push(document, "accessors", json!({
        "bufferView":view, "componentType":5126, "count":joint_count, "type":"MAT4"
    }))
}

fn joint_nodes(
    document: &mut Value,
    joints: &[Joint],
    target_scenes: &[usize],
    selected: bool,
    cancel: &AtomicBool,
) -> Result<(usize, Vec<usize>, Vec<Mat4>), String> {
    if joints.is_empty() {
        return Err("骨架必须包含关节".into());
    }
    let mut names: HashSet<&str> = HashSet::new();
    if !selected {
        for node in list(document, "nodes")? {
            active(cancel)?;
            if let Some(name) = node["name"].as_str() {
                names.try_reserve(1).map_err(|_| "无法分配 GLB 节点名称索引")?;
                names.insert(name);
            }
        }
    }
    names.try_reserve(joints.len()).map_err(|_| "无法分配 GLB 骨架关节名称索引")?;
    let mut rotations = reserved(joints.len(), "无法分配 GLB 骨架旋转")?;
    for joint in joints {
        active(cancel)?;
        if joint.name.is_empty()
            || !names.insert(joint.name.as_str())
            || !joint.position.is_finite()
        {
            return Err("骨架有无效位置、空名或与现有节点重复的名称".into());
        }
        rotations.push(normalized_rotation(joint.rotation)?);
    }
    drop(names);
    validate_joint_parents(joints, cancel)?;
    // 新骨架沿用原文件的顶层 extras，先阻止旧集合的越界成员命中新根。
    GlbStructure::check_bone_collection_indices(document)?;
    let start = list(document, "nodes")?.len();
    start.checked_add(joints.len()).and_then(|end| end.checked_add(1))
        .ok_or("加入骨架后的节点索引超出可表示范围")?;
    let children = joint_children(joints, cancel)?;
    let mut indices = reserved(joints.len(), "无法分配 GLB 关节节点编号")?;
    let mut roots = Vec::new();
    let mut inverse = reserved(joints.len(), "无法分配 GLB 逆绑定矩阵")?;
    for (index, joint) in joints.iter().enumerate() {
        active(cancel)?;
        let node_index = start + index;
        indices.push(node_index);
        if joint.parent.is_none() {
            push_reserved(&mut roots, Value::from(node_index), "无法分配 GLB 骨架根关节")?;
        }
        let rotation = rotations[index];
        let conjugate = rotation.conjugate();
        inverse.push(Mat4::from_rotation_translation(
            conjugate,
            conjugate * -joint.position,
        ));
        let (translation, rotation) = joint.parent.map_or((joint.position, rotation), |parent| {
            let parent_inverse = rotations[parent].conjugate();
            (
                parent_inverse * (joint.position - joints[parent].position),
                (parent_inverse * rotation).normalize(),
            )
        });
        if !translation.is_finite() {
            return Err("骨架局部位置超出可表示范围".into());
        }
        let mut node = json!({"translation": translation.to_array(), "rotation": rotation.to_array()});
        node["name"] = Value::String(copy_joint_name(&joint.name)?);
        if !children[index].is_empty() {
            node["children"] =
                joint_indices_value(children[index].iter().map(|&child| start + child), cancel)?;
        }
        push(document, "nodes", node)?;
    }
    let mut node = json!({"name":"FeathriseRig"});
    node["children"] = Value::Array(roots);
    let skeleton = push(document, "nodes", node)?;
    for &index in target_scenes {
        active(cancel)?;
        let scene = &mut document["scenes"][index];
        if scene.get("nodes").is_none() {
            scene["nodes"] = json!([]);
        }
        push_reserved(
            scene["nodes"].as_array_mut().unwrap(),
            Value::from(skeleton),
            "无法扩容 GLB 场景根节点",
        )?;
    }
    Ok((skeleton, indices, inverse))
}

pub(super) fn encode(
    model: GlbModel,
    joints: &[Joint],
    weights: &[VertexSkin],
    cancel: &AtomicBool,
) -> Result<GlbOutput, String> {
    encode_rig(model, joints, weights, None, cancel)
}

type ExistingRig = (usize, Vec<usize>, Vec<Mat4>);

/// 手工骨架已是当前文档的真实节点。权重、蒙皮、分片和发布复检全部复用自动绑骨主流程。
pub(in crate::rigging) fn bind_manual(source: &mut GlbStructure) -> Result<(), String> {
    feathrise_editor_animation_model::data::verify_scene_mesh_edit(source)?;
    let cancel = &AtomicBool::new(false);
    let bytes = Arc::new(source.encode()?);
    let (json, _) = container(&bytes, cancel)?;
    let nodes = list(&json, "nodes")?;
    let graph = NodeGraph::parse(nodes, cancel)?;
    let (visible, _) = graph.scene_nodes(list(&json, "scenes")?, 0, None, cancel)?;
    let mut indices = Vec::new();
    let mut slots = vec![None; nodes.len()];
    let mut selection = RigSelection { scene: 0, nodes: Vec::new() };
    for (index, value) in nodes.iter().enumerate().filter(|(i, _)| visible[*i]) {
        if feathrise_editor_animation_model::data::is_manual_joint(value) {
            slots[index] = Some(indices.len());
            indices.push(index);
        }
        if value.get("mesh").is_some() && value.get("skin").is_none() {
            selection.nodes.push(index);
        }
    }
    if selection.nodes.is_empty() { return Err("场景中没有待绑定的网格".into()); }
    let mut root = None;
    let mut expected = HashSet::new();
    let mut inverse = Vec::with_capacity(indices.len());
    let mut joints = Vec::with_capacity(indices.len());
    for &node in &indices {
        let parent = graph.parents[node].and_then(|parent| slots[parent]);
        if parent.is_none() && (graph.parents[node].is_some() || root.replace(node).is_some()) {
            return Err("请用设置父骨骼将手动骨架连接到同一个根关节".into());
        }
        let name = nodes[node]["name"].as_str().filter(|s| !s.is_empty()).ok_or("关节缺少名称")?;
        if !expected.insert(name.to_owned()) { return Err("骨骼名称重复".into()); }
        let world = graph.world[node];
        joints.push(Joint { name: name.to_owned(), parent,
            rotation: rigid_basis(world)?, position: world.w_axis.truncate() });
        inverse.push(world.inverse());
    }
    let root = root.ok_or("请先创建手动骨架")?;
    let model = decode_selection(bytes, Some(&selection), cancel)?;
    if model.target_scenes.iter().any(|&scene| !list(&json["scenes"][scene], "nodes")
        .is_ok_and(|roots| roots.iter().any(|item| item.as_u64() == Some(root as u64)))) {
        return Err("共享网格与手动骨架不在同一组场景内".into());
    }
    let (weights, _) = super::weights::solve(&model.geometry, &joints, cancel)?;
    let bytes = encode_rig(model, &joints, &weights, Some((root, indices, inverse)), cancel)?.into_bytes(cancel)?;
    verify_selection(&bytes, &selection, &expected, cancel)?;
    *source = GlbStructure::from_bytes(&bytes)?;
    Ok(())
}

fn encode_rig(
    model: GlbModel, joints: &[Joint], weights: &[VertexSkin],
    existing: Option<ExistingRig>, cancel: &AtomicBool,
) -> Result<GlbOutput, String> {
    active(cancel)?;
    let GlbModel {
        geometry,
        source,
        mut document,
        binary,
        parts,
        target_scenes,
        selected,
    } = model;
    if weights.len() != geometry.vertices.len() {
        return Err("蒙皮回执的顶点数量与原网格不一致".into());
    }
    drop(geometry);
    // 先核对真实 GLB 长度字段并预留新增载荷，关节总数不再受任意元数据预算限制。
    let additions_len = joints.len().checked_mul(64)
        .and_then(|per_skin| per_skin.checked_mul(parts.len()))
        .and_then(|binds| weights.len().checked_mul(SKIN_STRIDE).and_then(|skin| skin.checked_add(binds)))
        .ok_or("蒙皮载荷长度超出可表示范围")?;
    let minimum_len = GLB_HEADER_BYTES.checked_add(binary.len()).and_then(|size| size.checked_add(additions_len))
        .and_then(|size| size.checked_add(source.len().checked_sub(binary.end)?))
        .ok_or("蒙皮 GLB 长度超出可表示范围")?;
    u32::try_from(minimum_len).map_err(|_| "蒙皮 GLB 超出格式可表示的文件长度")?;
    let palette = output_palette(weights, joints.len(), cancel)?;
    let mut local_palettes = Vec::new();
    let mut shared = filled(list(&document, "meshes")?.len(), false, "无法分配 GLB 共享网格索引", cancel)?;
    if matches!(&palette, AuthorOrder::Split) {
        // 文件的多个节点可以共用完整参考骨架而有不同活动槽。仅对单节点仍写不下的输入分片。
        local_palettes = reserved(parts.len(), "无法分配节点关节顺序")?;
        for part in &parts {
            let order = output_palette(&weights[part.weight_range()], joints.len(), cancel)?;
            if matches!(&order, AuthorOrder::Split) {
                // 同一原网格可被普通和分片实例共享，普通实例写入时必须复制网格。
                shared[part.mesh] = true;
            }
            local_palettes.push(order);
        }
    }
    let (skeleton, joint_indices, inverse) = match existing {
        Some(rig) => rig,
        None => joint_nodes(&mut document, joints, &target_scenes, selected, cancel)?,
    };
    let mut additions = reserved(additions_len, "无法分配蒙皮载荷")?;
    let global_view = if local_palettes.is_empty() {
        Some(append_vertex_skin::<true>(&mut document, weights, joints.len(), &palette, &mut additions, binary.len(), cancel)?)
    } else {
        None
    };
    let mut partitions = Vec::new();
    for (part_index, part) in parts.into_iter().enumerate() {
        active(cancel)?;
        let order = local_palettes.get(part_index).unwrap_or(&palette);
        let is_split = matches!(order, AuthorOrder::Split);
        let mut part_inverse = if is_split { reserved(inverse.len(), "无法分配分片作者逆绑定")? } else { Vec::new() };
        let joint_source = |index| match order {
            AuthorOrder::Reordered { order, .. } => order[index],
            _ => index,
        };
        let bind_offset = binary.len() + additions.len();
        for index in 0..inverse.len() {
            if index % 4096 == 0 { active(cancel)?; }
            // glTF/Bevy 使用世界关节矩阵乘逆绑定。按网格实例乘回原世界矩阵，
            // 静止时顶点仍在原位置，平移、旋转和非等比网格变换均保留。
            let matrix = inverse[joint_source(index)] * part.world;
            if !matrix.is_finite() || matrix.w_axis.w != 1.0 {
                return Err("网格逆绑定矩阵超出可表示范围".into());
            }
            for value in matrix.to_cols_array() {
                additions.extend(value.to_le_bytes());
            }
            if is_split { part_inverse.push(matrix); }
        }
        let bind = append_bind_accessor(&mut document, bind_offset, joints.len())?;
        let mut skin = json!({"inverseBindMatrices":bind, "skeleton":skeleton});
        skin["joints"] = joint_indices_value((0..joint_indices.len()).map(|i| joint_indices[joint_source(i)]), cancel)?;
        let skin = push(&mut document, "skins", skin)?;
        document["nodes"][part.node]["skin"] = json!(skin);
        if is_split {
            let source_binary = &source[binary.clone()];
            let prepared = partition::NewPartition::prepare(&document, source_binary, &part, skin, part_inverse, weights, cancel)?;
            push_reserved(&mut partitions, prepared, "无法扩容绑骨分片请求")?;
            continue;
        }
        let (skin_view, first_vertex) = if let Some(view) = global_view {
            (view, 0)
        } else {
            let range = part.weight_range();
            let first = range.start;
            let view = append_vertex_skin::<true>(&mut document, &weights[range], joints.len(), order, &mut additions, binary.len(), cancel)?;
            (view, first)
        };
        let mesh = append_skin_attributes(&mut document, &part, skin_view, first_vertex, cancel)?;
        // 场景选区可能与未选节点共享网格，必须复制网格元数据而不改动原定义。
        let mesh = if selected || std::mem::replace(&mut shared[part.mesh], true) {
            push(&mut document, "meshes", mesh)?
        } else {
            document["meshes"][part.mesh] = mesh;
            part.mesh
        };
        document["nodes"][part.node]["mesh"] = json!(mesh);
    }
    document["buffers"][0]["byteLength"] = json!(binary.len() + additions.len());
    let (document, partitioned_binary) = if partitions.is_empty() {
        (document, None)
    } else {
        let (document, payload) = partition::write(document, &source[binary.clone()], &additions, &partitions, cancel)?;
        additions = Vec::new();
        (document, Some(payload))
    };
    GlbOutput::assemble(source, binary, document, additions, partitioned_binary, cancel)
}

/// 选区候选可能包含既有未蒙皮网格和动画，不能套用整文件绑骨验收规则。
pub(super) fn verify_selection(
    bytes: &[u8],
    selection: &RigSelection,
    expected: &HashSet<String>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    active(cancel)?;
    let (document, _) = container(bytes, cancel)?;
    let (_, metadata) = chunk(bytes, 12)?;
    // 容器长度已验证，用独立解析器核对结构时直接读取 JSON，避免为回执复制完整 BIN。
    gltf::Gltf::from_slice(&bytes[metadata])
        .map_err(|error| format!("绑骨候选 GLB 无法重读：{error}"))?;
    let nodes = list(&document, "nodes")?;
    let meshes = list(&document, "meshes")?;
    let skins = list(&document, "skins")?;
    let accessors = list(&document, "accessors")?;
    let mut author_sources = None;
    for &node_index in &selection.nodes {
        active(cancel)?;
        let node = nodes.get(node_index).ok_or("绑骨候选节点越界")?;
        let mesh = meshes.get(index(&node["mesh"])?).ok_or("绑骨候选网格越界")?;
        let skin = skins.get(index(&node["skin"])?).ok_or("绑骨候选蒙皮越界")?;
        // 首片仅使用局部关节；完整参考骨架从该节点校验过的作者蒙皮取得。
        let physical = list(skin, "joints")?;
        let joints = if physical.len() == expected.len() {
            physical
        } else {
            if author_sources.is_none() {
                author_sources = Some(verified_skin_sources(&document, || GlbStructure::from_bytes(bytes), cancel)?);
            }
            let &(_, source_skin) = author_sources.as_ref().and_then(|sources| sources.get(&node_index))
                .ok_or("绑骨候选关节与参考骨架不一致")?;
            list(skins.get(source_skin).ok_or("绑骨候选作者蒙皮越界")?, "joints")?
        };
        if joints.len() != expected.len() {
            return Err("绑骨候选关节与参考骨架不一致".into());
        }
        let mut names = HashSet::new();
        names.try_reserve(joints.len()).map_err(|_| "无法分配绑骨候选关节名称索引")?;
        for joint in joints {
            active(cancel)?;
            let name = nodes
                .get(index(joint)?)
                .and_then(|node| node["name"].as_str())
                .ok_or("绑骨候选关节名称无效")?;
            if !expected.contains(name) || !names.insert(name) {
                return Err("绑骨候选关节与参考骨架不一致".into());
            }
        }
        let primitives = list(mesh, "primitives")?;
        if primitives.is_empty() {
            return Err("绑骨候选网格没有 primitive".into());
        }
        for primitive in primitives {
            active(cancel)?;
            let attributes = &primitive["attributes"];
            let position = accessors.get(index(&attributes["POSITION"])?).ok_or("绑骨候选顶点越界")?;
            let joints = accessors.get(index(&attributes["JOINTS_0"])?).ok_or("绑骨候选关节属性越界")?;
            let weights = accessors.get(index(&attributes["WEIGHTS_0"])?).ok_or("绑骨候选权重属性越界")?;
            if joints["componentType"] != 5123 || joints["type"] != "VEC4"
                || weights["componentType"] != 5126 || weights["type"] != "VEC4"
                || joints["count"] != position["count"] || weights["count"] != position["count"]
            {
                return Err("绑骨候选顶点关节或权重属性不匹配".into());
            }
        }
    }
    active(cancel)
}

#[cfg(test)]
#[path = "rigging_native_glb_tests.rs"]
mod tests;
