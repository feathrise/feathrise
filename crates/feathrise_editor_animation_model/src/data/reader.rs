//! 受检解析 GLB/GLTF 动画；无法编辑的访问器和通道继续沿用原 JSON/BIN。

use super::{external::ExternalCapture, morph::{MorphNode, check_morph_extensions, read_morph_nodes, read_morph_samples}, types::*};
use base64::{Engine, engine::general_purpose::STANDARD};
use bevy::math::{Mat4, Quat, Vec3};
use serde_json::Value;
use std::{path::Path, sync::Arc};

pub(super) const JSON_CHUNK: u32 = 0x4e4f534a;
pub(super) const BIN_CHUNK: u32 = 0x004e4942;

impl AnimationDocument {
    pub fn source_path(&self) -> &Path {
        &self.source.path
    }

    pub fn skin_preview_topology(&self) -> Arc<[PreviewJoint]> {
        self.source.preview_joints.clone()
    }

    /// 有骨架时直接使用后台加载时准备的轮廓。纯动作仍由片段决定骨段，挂点无需先插帧。
    pub fn animation_preview_topology(&self, channels: &[Channel]) -> Arc<[PreviewJoint]> {
        if !self.source.preview_joints.is_empty() { return self.source.preview_markers.clone(); }
        let sockets = self.source.preview_markers.iter().map(|joint| joint.node);
        let mut joints = preview_joint_topology(&self.nodes, channels.iter().map(|channel| channel.node).chain(sockets));
        if !self.source.preview_markers.is_empty() {
            for joint in &mut joints {
                if feathrise_scene_content::sockets::valid(&self.nodes[joint.node].name) {
                    joint.socket = true;
                    joint.parent = None;
                }
            }
        }
        joints.into()
    }

    /// 结构操作保持节点编号，但多个 skin 合并后的面板序号可能变化。复用后台构建的反查表。
    pub fn joint_slot(&self, node: usize) -> Option<usize> {
        self.source.joint_slots.get(&node).copied()
    }

    pub fn joint_parent_world(&self, slot: usize) -> Option<Mat4> {
        self.source.rest_parents.get(slot).copied()
    }

    /// 原生预览按 Scene0 节点索引匹配世界实例，其他场景的节点不参与模型发布条件。
    pub fn scene_node_indices(&self) -> Vec<usize> {
        scene0_node_indices(&self.source.json)
    }

    /// 只采纳 Scene0 实际蒙皮网格的关节，防止同名空节点或其他场景的骨架被当作模型。
    pub fn scene_skin(
        &self,
    ) -> (Vec<bool>, Vec<(usize, Vec3, Vec3)>) {
        let json = &self.source.json;
        let mut joints = vec![false; self.nodes.len()];
        let mut bounds = Vec::new();
        let index = |value: &Value| value.as_u64().and_then(|value| usize::try_from(value).ok());
        let nodes = array(json, "nodes");
        for node_index in self.scene_node_indices() {
            let node = &nodes[node_index];
            let (Some(skin), Some(mesh)) = (
                index(&node["skin"]).and_then(|i| array(json, "skins").get(i)),
                index(&node["mesh"]).and_then(|i| array(json, "meshes").get(i)),
            ) else {
                continue;
            };
            for joint in array(skin, "joints").iter().filter_map(index) {
                if let Some(joint) = joints.get_mut(joint) {
                    *joint = true;
                }
            }
            for primitive in array(mesh, "primitives") {
                let Some(position) = index(&primitive["attributes"]["POSITION"])
                    .and_then(|i| array(json, "accessors").get(i))
                else {
                    continue;
                };
                let (Some(minimum), Some(maximum)) = (position.get("min"), position.get("max")) else {
                    continue;
                };
                // 取景只读取 accessor 元数据，网格顶点仍交给原 Bevy 资源加载链。
                if let (Ok(minimum), Ok(maximum)) = (
                    float_array(Some(minimum), [0.0; 3]),
                    float_array(Some(maximum), [0.0; 3]),
                ) {
                    bounds.push((node_index, Vec3::from_array(minimum), Vec3::from_array(maximum)));
                }
            }
        }
        (joints, bounds)
    }

    /// 文件 IO 与完整解析随资源规模增长，调用方必须从唯一后台 IO 槽进入。
    pub fn load(path: &Path) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|error| format!("无法打开动画文件：{error}"))?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取动画文件失败：{error}"))?;
        Self::from_bytes(&path, bytes)
    }

    pub(super) fn from_bytes(path: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        Self::from_bytes_with_external(path, bytes, None)
    }

    /// 草稿换代沿用来源字节，不能在编辑过程中悄悄重读已经变化的外部资源。
    pub(super) fn from_frozen_bytes(&self, bytes: Vec<u8>) -> Result<Self, String> {
        Self::from_bytes_with_external(&self.source.path, bytes, Some(self.source.external.as_ref()))
    }

    pub(super) fn from_bytes_with_external(path: &Path, bytes: Vec<u8>, inherited: Option<&[super::external::FrozenExternal]>) -> Result<Self, String> {
        let glb = bytes.starts_with(b"glTF");
        let chunks = if glb {
            read_chunks(&bytes)?
        } else {
            Vec::new()
        };
        let json_bytes = if glb {
            chunks
                .iter()
                .find(|chunk| chunk.kind == JSON_CHUNK)
                .map(|chunk| chunk.bytes.as_ref())
                .ok_or("GLB 缺少 JSON 数据块")?
        } else {
            bytes.as_slice()
        };
        let json: Value = serde_json::from_slice(json_bytes)
            .map_err(|error| format!("动画 JSON 无效：{error}"))?;
        if json.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
            return Err("动画编辑器只支持 glTF 2.0".into());
        }
        let mut external = ExternalCapture::new(path, inherited);
        let mut buffers = Vec::new();
        for (index, buffer) in array(&json, "buffers").iter().enumerate() {
            let data = match buffer.get("uri").and_then(Value::as_str) {
                Some(uri) => read_external_buffer(&mut external, uri)?,
                None if glb && index == 0 => chunks
                    .iter()
                    .find(|chunk| chunk.kind == BIN_CHUNK)
                    .map(|chunk| chunk.bytes.clone())
                    .ok_or("GLB 缺少 BIN 数据块")?,
                None => return Err(format!("buffer {index} 缺少有效数据源")),
            };
            let length = index_field(buffer, "byteLength")?;
            if length > data.len() {
                return Err(format!("buffer {index} 数据短于声明长度"));
            }
            buffers.push(data);
        }
        let mut warnings = Vec::new();
        let mut missing_external_image = false;
        for image in array(&json, "images") {
            let Some(uri) = image.get("uri") else { continue; };
            let Some(uri) = uri.as_str() else {
                warnings.push("图片 URI 无效，外部来源无法冻结".into());
                missing_external_image = true;
                continue;
            };
            if uri.starts_with("data:") { continue; }
            if let Err(error) = external.capture(uri) {
                if inherited.is_some() { return Err(error); }
                warnings.push(format!("图片来源未冻结，仅可查看：{error}"));
                missing_external_image = true;
            }
        }
        let binary = chunks.iter().find(|chunk| chunk.kind == BIN_CHUNK)
            .map_or_else(Arc::default, |chunk| chunk.bytes.clone());
        let structure = super::GlbStructure::from_parts(json, chunks, binary,
            buffers.iter().cloned().map(Some).collect(), external.finish());
        Self::from_structure_data(path, bytes.into(), Arc::new(structure), buffers, warnings, missing_external_image, false)
    }

    /// 普通 GLB 的内存编辑已拥有合法的访问器和冻结资源，直接沿用文件读取时的动画、骨架和槽位核验。
    pub(super) fn from_draft_structure(&self, structure: super::GlbStructure) -> Result<Self, String> {
        // 网格事务只能新增顶点属性，原有动画采样器仍引用冻结基线。不能为重读动作拼接整份 BIN。
        let buffers = structure.base_buffers()?;
        for index in 0..buffers.len() {
            if index_field(&structure.json["buffers"][index], "byteLength")? > structure.buffer_len(index)? {
                return Err(format!("buffer {index} 数据短于声明长度"));
            }
        }
        Self::from_structure_data(&self.source.path, self.source.bytes.clone(), Arc::new(structure), buffers, Vec::new(), false, true)
    }

    fn from_structure_data(path: &Path, bytes: Arc<[u8]>, structure: Arc<super::GlbStructure>, buffers: Vec<Arc<[u8]>>,
        mut warnings: Vec<String>, missing_external_image: bool, deferred_geometry: bool) -> Result<Self, String> {
        let glb = !structure.chunks.is_empty();
        let json = &structure.json;
        let nodes = read_nodes(json)?;
        let morph_nodes = read_morph_nodes(json);
        let mut clips = Vec::new();
        for (clip_index, animation) in array(json, "animations").iter().enumerate() {
            let name = animation
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("动画 {}", clip_index + 1));
            let mut channels = Vec::new();
            for (channel_index, channel) in array(animation, "channels").iter().enumerate() {
                match read_channel(json, &buffers, &nodes, &morph_nodes, animation, channel, channel_index) {
                    Ok(channel) => channels.push(channel),
                    Err(error) => warnings.push(format!(
                        "{name} · 通道 {}只读保留：{error}",
                        channel_index + 1
                    )),
                }
            }
            clips.push(Clip {
                name,
                channels,
                events: Default::default(),
                source_index: clip_index,
            });
        }
        let read_only =
            !glb || missing_external_image || json.get("buffers").is_some_and(|value| !value.is_array());
        if read_only && !missing_external_image {
            warnings.push(
                "此文件不是可写的 GLB，仅支持查看".into(),
            );
        }
        let (preview_joints, preview_markers) = read_preview_joints(json, &nodes);
        let bone_collections = super::bone_collections::BoneCollections::read(json).unwrap_or_else(|error| {
            warnings.push(format!("骨骼集合只读保留：{error}"));
            Default::default()
        });
        let rig = super::rigging::read(json, &nodes).unwrap_or_else(|error| {
            warnings.push(format!("骨骼约束只读保留：{error}"));
            super::RigDefinition::default()
        });
        let rest_parents = super::joint_pose::rest_parents(&nodes, &preview_joints);
        let mut animation_nodes = if read_only {
            Vec::new()
        } else if !preview_joints.is_empty() {
            preview_joints.iter().map(|joint| joint.node).collect()
        } else if array(json, "scenes").is_empty() {
            (0..nodes.len()).collect() // 无 Scene 的纯动作文件仍可用自身骨架创建片段。
        } else {
            scene0_node_indices(json)
        };
        animation_nodes.sort_unstable();
        // glTF 动画不能指向使用 matrix 的节点，保留这类节点的原始变换。
        animation_nodes.retain(|&index| json["nodes"][index].get("matrix").is_none());
        let mut document = Self {
            nodes,
            warnings,
            read_only,
            source_identity: Arc::new(()),
            preserved_channel_counts: array(json, "animations").iter()
                .map(|animation| array(animation, "channels").len()).collect(),
            removed_clips: Default::default(),
            retained_clips: Default::default(),
            clip_durations: Default::default(),
            materials: Default::default(),
            joint_limits: Default::default(),
            structure_disk: None,
            source: Arc::new(Source {
                path: path.to_owned(),
                bytes,
                structure,
                deferred_geometry,
                external_complete: !missing_external_image,
                #[cfg(test)]
                buffers,
                original_clips: Arc::from(clips.as_slice()),
                morph_nodes,
                joint_slots: preview_joints.iter().enumerate().map(|(i, joint)| (joint.node, i)).collect(),
                preview_joints,
                preview_markers,
                bone_collections,
                rig,
                rest_parents,
                animation_nodes,
            }),
            clips,
        };
        document.read_material_channels()?;
        document.read_event_tracks()?;
        Ok(document)
    }
}

fn scene0_node_indices(json: &Value) -> Vec<usize> {
    let index = |value: &Value| value.as_u64().and_then(|value| usize::try_from(value).ok());
    let nodes = array(json, "nodes");
    let mut stack: Vec<_> = array(json, "scenes")
        .first()
        .into_iter()
        .flat_map(|scene| array(scene, "nodes").iter().filter_map(index))
        .collect();
    let mut seen = vec![false; nodes.len()];
    let mut indices = Vec::new();
    while let Some(node) = stack.pop() {
        if let Some(visited) = seen.get_mut(node)
            && !std::mem::replace(visited, true)
        {
            indices.push(node);
            stack.extend(array(&nodes[node], "children").iter().filter_map(index));
        }
    }
    indices
}

fn read_preview_joints(json: &Value, nodes: &[Node]) -> (Arc<[PreviewJoint]>, Arc<[PreviewJoint]>) {
    let skins = array(json, "skins");
    let index = |value: &Value| usize::try_from(value.as_u64()?).ok();
    let source_nodes = array(json, "nodes");
    let scene = scene0_node_indices(json);
    let mut mesh_nodes = scene.iter().copied()
        .map(|node| &source_nodes[node])
        .filter(|node| index(&node["mesh"]).is_some())
        .peekable();
    let used_skins: Vec<_> = if mesh_nodes.peek().is_some() {
        mesh_nodes.filter_map(|node| skins.get(index(&node["skin"])?)).collect()
    } else {
        // 纯动作可能保留未被网格引用的 skin。此时直接读取其中记录的关节。
        skins.iter().collect()
    };
    // 未蒙皮的作者骨骼仍是实际节点，重开时可继续挤出和制作动作。已绑定的节点沿用原有槽序。
    let bound = used_skins.into_iter().flat_map(|skin| array(skin, "joints").iter().filter_map(index));
    let mut manual: Vec<_> = scene.iter().copied().filter(|&i| super::is_manual_joint(&source_nodes[i])).collect();
    manual.sort_unstable();
    let joints: Arc<[_]> = joint_topology(nodes, bound.chain(manual),
        |i| source_nodes[i]["extras"]["feathrise_joint_bridge"] == true).into();
    let mut sockets = scene.into_iter().filter(|&i| feathrise_scene_content::sockets::valid(&nodes[i].name)).peekable();
    if sockets.peek().is_none() { return (joints.clone(), joints); }
    // 复用骨架的渲染与选中，保留手工桥接的骨段。独立挂点不参与父骨段拾取。
    let bound: std::collections::HashSet<_> = joints.iter().map(|joint| joint.node).collect();
    let markers = joints.iter().copied().chain(sockets.filter(|i| !bound.contains(i))
        .map(|node| PreviewJoint { node, parent: None, socket: true })).collect();
    (joints, markers)
}

pub fn preview_joint_topology(nodes: &[Node], indices: impl IntoIterator<Item = usize>) -> Vec<PreviewJoint> {
    joint_topology(nodes, indices, |_| false)
}

fn joint_topology(nodes: &[Node], indices: impl IntoIterator<Item = usize>, bridge: impl Fn(usize) -> bool) -> Vec<PreviewJoint> {
    let mut slots = vec![None; nodes.len()];
    let mut joints = Vec::new();
    for node in indices {
        if let Some(slot) = slots.get_mut(node)
            && slot.is_none()
        {
            *slot = Some(joints.len());
            joints.push(PreviewJoint { node, parent: None, socket: false });
        }
    }
    for joint in &mut joints {
        // 动作过渡节点参与实际姿态计算，骨架只连两端。普通场景包装仍断开，不跨模型连线。
        let mut parent = nodes[joint.node].parent;
        while let Some(i) = parent && bridge(i) { parent = nodes[i].parent; }
        joint.parent = parent.and_then(|i| slots.get(i).copied().flatten());
    }
    joints
}

pub(super) fn array<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub(super) fn index_field(value: &Value, name: &str) -> Result<usize, String> {
    value
        .get(name)
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| format!("缺少合法 {name}"))
}

pub(super) fn read_chunks(bytes: &[u8]) -> Result<Vec<Chunk>, String> {
    Ok(read_chunk_ranges(bytes)?.into_iter().map(|(kind, range)| Chunk {
        kind, bytes: Arc::from(&bytes[range]),
    }).collect())
}

/// 共用格式校验但不复制 BIN；外链清单只需要读取 JSON 范围。
pub(super) fn read_chunk_ranges(bytes: &[u8]) -> Result<Vec<(u32, std::ops::Range<usize>)>, String> {
    if bytes.len() < 12 || read_u32(bytes, 4)? != 2 || read_u32(bytes, 8)? as usize != bytes.len() {
        return Err("GLB 文件头、版本或总长度无效".into());
    }
    let mut chunks = Vec::new();
    let mut offset = 12usize;
    while offset < bytes.len() {
        let length = read_u32(bytes, offset)? as usize;
        let kind = read_u32(bytes, offset + 4)?;
        if length % 4 != 0 {
            return Err("GLB 数据块未按四字节对齐".into());
        }
        let start = offset.checked_add(8).ok_or("GLB 数据块偏移溢出")?;
        let end = start.checked_add(length).ok_or("GLB 数据块长度溢出")?;
        bytes.get(start..end).ok_or("GLB 数据块超出文件边界")?;
        if chunks.is_empty() && kind != JSON_CHUNK {
            return Err("GLB 第一块必须为 JSON".into());
        }
        if chunks.iter().any(|(previous, _)| *previous == kind)
            && matches!(kind, JSON_CHUNK | BIN_CHUNK)
        {
            return Err("GLB 存在重复 JSON/BIN 数据块".into());
        }
        chunks.push((kind, start..end));
        offset = end;
    }
    Ok(chunks)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset.checked_add(4).ok_or("GLB 偏移溢出")?;
    let data = bytes.get(offset..end).ok_or("GLB 数据块头不完整")?;
    Ok(u32::from_le_bytes(
        data.try_into().map_err(|_| "GLB 字段长度无效")?,
    ))
}

pub(super) fn read_external_buffer(external: &mut ExternalCapture<'_>, uri: &str) -> Result<Arc<[u8]>, String> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (header, payload) = data.split_once(',').ok_or("buffer data URI 缺少数据分隔符")?;
        let header = decode_buffer_uri(header)?;
        let header = std::str::from_utf8(&header).map_err(|_| "buffer data URI 的类型不是 UTF-8")?;
        let (mime, encoded) = header.strip_suffix(";base64").map_or((header, false), |mime| (mime, true));
        if !matches!(mime, "application/octet-stream" | "application/gltf-buffer") {
            return Err("buffer data URI 的媒体类型不受支持".into());
        }
        // 先按 URI 字节解转义；二进制数据本身不要求是 UTF-8，编码格式由 MIME 后缀决定。
        let payload = decode_buffer_uri(payload)?;
        let bytes = if encoded {
            STANDARD.decode(payload).map_err(|error| format!("buffer data URI 的 base64 无效：{error}"))?
        } else { payload };
        return Ok(bytes.into());
    }
    external.capture(uri)
}

pub(super) fn decode_buffer_uri(uri: &str) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::new();
    let mut bytes = uri.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes
                .next()
                .and_then(|byte| (byte as char).to_digit(16))
                .ok_or("buffer URI 转义无效")?;
            let low = bytes
                .next()
                .and_then(|byte| (byte as char).to_digit(16))
                .ok_or("buffer URI 转义无效")?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    Ok(decoded)
}

pub(super) fn float_array<const N: usize>(
    value: Option<&Value>,
    fallback: [f32; N],
) -> Result<[f32; N], String> {
    let Some(value) = value else {
        return Ok(fallback);
    };
    let values = value
        .as_array()
        .filter(|values| values.len() == N)
        .ok_or("节点变换维度无效")?;
    let mut output = [0.0; N];
    for (slot, value) in output.iter_mut().zip(values) {
        *slot = value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or("节点变换包含无效数字")?;
    }
    Ok(output)
}

pub(super) fn read_nodes(json: &Value) -> Result<Vec<Node>, String> {
    let source_nodes = array(json, "nodes");
    let mut nodes = Vec::with_capacity(source_nodes.len());
    for (index, node) in source_nodes.iter().enumerate() {
        let (scale, rotation, translation) = if node.get("matrix").is_some() {
            let matrix = Mat4::from_cols_array(&float_array(
                node.get("matrix"),
                Mat4::IDENTITY.to_cols_array(),
            )?);
            // 矩阵节点的作者源仍保留原 matrix；此分解仅用于骨架可视化。
            if matrix.determinant().abs() <= f32::EPSILON {
                return Err(format!("节点 {index} 的矩阵不可分解"));
            }
            matrix.to_scale_rotation_translation()
        } else {
            (
                Vec3::from_array(float_array(node.get("scale"), [1.0; 3])?),
                Quat::from_array(float_array(node.get("rotation"), [0.0, 0.0, 0.0, 1.0])?),
                Vec3::from_array(float_array(node.get("translation"), [0.0; 3])?),
            )
        };
        if !translation.is_finite()
            || !rotation.is_finite()
            || !scale.is_finite()
            || !rotation.length_squared().is_finite()
            || rotation.length_squared() <= f32::EPSILON
        {
            return Err(format!("节点 {index} 包含无效变换"));
        }
        nodes.push(Node {
            name: node
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("节点 {index}")),
            parent: None,
            translation: translation.to_array(),
            rotation: rotation.normalize().to_array(),
            scale: scale.to_array(),
        });
    }
    for (parent, node) in source_nodes.iter().enumerate() {
        for child in array(node, "children") {
            let child = child
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .ok_or("节点 children 索引无效")?;
            let node = nodes.get_mut(child).ok_or("节点 children 超出范围")?;
            if node.parent.replace(parent).is_some() || child == parent {
                return Err("节点层级含重复父级或循环".into());
            }
        }
    }
    // 线性三色校验避免深骨架递归栈溢出，也避免逐节点追父导致 O(n²)。
    let mut colors = vec![0u8; nodes.len()];
    for start in 0..nodes.len() {
        let mut path = Vec::new();
        let mut cursor = Some(start);
        while let Some(index) = cursor {
            match colors[index] {
                1 => return Err("节点层级包含循环".into()),
                2 => break,
                _ => {
                    colors[index] = 1;
                    path.push(index);
                    cursor = nodes[index].parent;
                }
            }
        }
        for index in path {
            colors[index] = 2;
        }
    }
    Ok(nodes)
}

fn read_channel(
    json: &Value,
    buffers: &[Arc<[u8]>],
    nodes: &[Node],
    morph_nodes: &[Option<MorphNode>],
    animation: &Value,
    channel: &Value,
    source_index: usize,
) -> Result<Channel, String> {
    let target = channel.get("target").ok_or("缺少 target")?;
    let path = target
        .get("path")
        .and_then(Value::as_str)
        .ok_or("缺少目标属性")?;
    let node = index_field(target, "node")?;
    let node_name = nodes.get(node).ok_or("目标节点不存在")?.name.clone();
    // weights 在关键帧中是完整权重向量，在 glTF 输出中按同一顺序展开为 SCALAR。
    let dimensions = match path {
        "translation" | "scale" => 3,
        "rotation" => 4,
        "weights" if json["nodes"][node].get("matrix").is_none() => {
            let morph = morph_nodes[node].as_ref().ok_or("weights 缺少有效的形态键或默认权重")?;
            morph.weights.len()
        }
        _ => return Err(format!("不支持 {path} 属性")),
    };
    let sampler = array(animation, "samplers")
        .get(index_field(channel, "sampler")?)
        .ok_or("sampler 不存在")?;
    let interpolation = sampler
        .get("interpolation")
        .and_then(Value::as_str)
        .unwrap_or("LINEAR");
    if !matches!(interpolation, "STEP" | "LINEAR" | "CUBICSPLINE") {
        return Err(format!("不支持插值 {interpolation}"));
    }
    let (times, values) = if path == "weights" {
        check_morph_extensions(&[channel, target])?;
        read_morph_samples(json, buffers, sampler)?
    } else {
        (
            read_accessor(json, buffers, index_field(sampler, "input")?, 1)?,
            read_accessor(json, buffers, index_field(sampler, "output")?, dimensions)?,
        )
    };
    let multiplier = if interpolation == "CUBICSPLINE" { 3 } else { 1 };
    let key_size = dimensions.checked_mul(multiplier).ok_or("关键帧维度溢出")?;
    if times.len().checked_mul(key_size) != Some(values.len()) {
        return Err("关键帧时间与输出数量不一致".into());
    }
    let mut keys = Vec::with_capacity(times.len());
    for (index, time) in times.into_iter().enumerate() {
        let start = index * key_size;
        let value_start = start + if multiplier == 3 { dimensions } else { 0 };
        keys.push(Keyframe {
            time,
            value: values[value_start..value_start + dimensions].to_vec(),
            in_tangent: if multiplier == 3 {
                values[start..start + dimensions].to_vec()
            } else {
                Vec::new()
            },
            out_tangent: if multiplier == 3 {
                values[start + 2 * dimensions..start + 3 * dimensions].to_vec()
            } else {
                Vec::new()
            },
        });
    }
    let result = Channel {
        node,
        path: path.into(),
        node_name,
        interpolation: interpolation.into(),
        keys,
        source_index,
    };
    result.validate()?;
    Ok(result)
}

pub(super) fn read_accessor(
    json: &Value,
    buffers: &[Arc<[u8]>],
    index: usize,
    dimensions: usize,
) -> Result<Vec<f32>, String> {
    let accessor = array(json, "accessors")
        .get(index)
        .ok_or("accessor 不存在")?;
    if accessor.get("sparse").is_some()
        || accessor.get("normalized").and_then(Value::as_bool) == Some(true)
        || accessor.get("componentType").and_then(Value::as_u64) != Some(5126)
    {
        return Err("仅可编辑非 sparse、非 normalized 的 FLOAT accessor".into());
    }
    let expected_type = match dimensions {
        1 => "SCALAR",
        3 => "VEC3",
        4 => "VEC4",
        16 => "MAT4",
        _ => unreachable!(),
    };
    if accessor.get("type").and_then(Value::as_str) != Some(expected_type) {
        return Err("accessor 维度与目标属性不一致".into());
    }
    let count = index_field(accessor, "count")?;
    if count == 0 {
        return Err("关键帧数量为零".into());
    }
    let view = array(json, "bufferViews")
        .get(index_field(accessor, "bufferView")?)
        .ok_or("bufferView 不存在")?;
    let buffer_index = index_field(view, "buffer")?;
    let buffer = buffers.get(buffer_index).ok_or("buffer 不存在")?;
    let declared_length = array(json, "buffers")
        .get(buffer_index)
        .map(|buffer| index_field(buffer, "byteLength"))
        .transpose()?
        .ok_or("buffer 声明不存在")?;
    let view_offset = view
        .get("byteOffset")
        .map(|_| index_field(view, "byteOffset"))
        .transpose()?
        .unwrap_or(0);
    let accessor_offset = accessor
        .get("byteOffset")
        .map(|_| index_field(accessor, "byteOffset"))
        .transpose()?
        .unwrap_or(0);
    let view_length = index_field(view, "byteLength")?;
    let packed = dimensions * 4;
    let stride = view
        .get("byteStride")
        .map(|_| index_field(view, "byteStride"))
        .transpose()?
        .unwrap_or(packed);
    if stride < packed || stride % 4 != 0 || accessor_offset % 4 != 0 || view_offset % 4 != 0 {
        return Err("FLOAT accessor 对齐或步长无效".into());
    }
    let span = (count - 1)
        .checked_mul(stride)
        .and_then(|span| span.checked_add(packed))
        .ok_or("accessor 数量溢出")?;
    let local_end = accessor_offset
        .checked_add(span)
        .ok_or("accessor 偏移溢出")?;
    let view_end = view_offset
        .checked_add(view_length)
        .ok_or("bufferView 偏移溢出")?;
    if local_end > view_length || view_end > declared_length || view_end > buffer.len() {
        return Err("accessor 超出 bufferView/buffer 边界".into());
    }
    let total = count.checked_mul(dimensions).ok_or("accessor 数量溢出")?;
    let mut result = Vec::with_capacity(total);
    for element in 0..count {
        let start = view_offset + accessor_offset + element * stride;
        for component in 0..dimensions {
            let offset = start + component * 4;
            let value = f32::from_le_bytes(
                buffer[offset..offset + 4]
                    .try_into()
                    .map_err(|_| "FLOAT 数据不完整")?,
            );
            if !value.is_finite() {
                return Err("关键帧包含非有限数字".into());
            }
            result.push(value);
        }
    }
    Ok(result)
}
