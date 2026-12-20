//! GLB 编辑面只描述现有三角的分组。渲染、蒙皮、材质仍以标准图元和角属性为准。

use super::{GlbStructure, accessor::check_cancel, index_value, list, object_at, publish_node_mesh};
use bevy::prelude::Vec3;
use feathrise_scene_content::{EditableMeshGeometry, MAX_EDITABLE_MESH_FACE_VERTICES};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

pub(super) const KEY: &str = "feathriseTopology";
pub(super) type Primitive = (Vec<Vec3>, Vec<u32>);

/// 一个编辑面只属于一个图元。边界引用索引流的角偏移，拆 UV 顶点后仍可追到原面。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditFace {
    pub primitive: usize,
    pub triangles: Vec<usize>,
    pub boundary: Vec<usize>,
}

#[derive(Default, Debug)]
pub struct MeshEditingData {
    pub faces: Vec<EditFace>,
    /// 作者手工标记的 UV 缝，保存图元和实际有向三角边的起始角偏移。
    pub seams: Vec<(usize, usize)>,
    /// 失效配方只允许保留标准图元并清除。与面映射、UV 缝的独立回退互不影响。
    pub modifiers: Option<super::MeshModifiers>,
    pub modifiers_stale: bool,
    /// 同图元属性完全一致的角具有相同编号。允许仅因导出拆点的相邻三角参加配对。
    pub corner_classes: Vec<Vec<usize>>,
    pub stale: bool,
    /// 缺失、退化或全部背向相邻面的法线。按原图元和属性角定位，不在界面帧读取访问器。
    pub bad_normals: Vec<(usize, usize)>,
}

pub(super) fn digest(parts: &[Primitive]) -> String {
    digest_checked(parts, None).expect("未传入取消标记")
}

fn digest_checked(parts: &[Primitive], cancel: Option<&AtomicBool>) -> Result<String, String> {
    let mut sha = Sha256::new();
    sha.update((parts.len() as u32).to_le_bytes());
    for (positions, indices) in parts {
        sha.update((positions.len() as u32).to_le_bytes());
        for block in positions.chunks(4096) {
            check_cancel(cancel)?;
            for point in block {
                for value in point.to_array() { sha.update(value.to_le_bytes()); }
            }
        }
        sha.update((indices.len() as u32).to_le_bytes());
        for block in indices.chunks(4096) {
            check_cancel(cancel)?;
            for index in block { sha.update(index.to_le_bytes()); }
        }
    }
    Ok(digest_hex(sha))
}

pub(super) fn digest_hex(sha: Sha256) -> String {
    sha.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn validate(faces: &[EditFace], parts: &[Primitive], cancel: Option<&AtomicBool>) -> Result<(), String> {
    let mut claimed = HashSet::new();
    for face in faces {
        check_cancel(cancel)?;
        let (positions, indices) = parts.get(face.primitive).ok_or("编辑面图元已变化")?;
        let n = face.boundary.len();
        if !(4..=MAX_EDITABLE_MESH_FACE_VERTICES).contains(&n) || face.triangles.len() != n - 2 {
            return Err("编辑面边界与三角数量不匹配".into());
        }
        let key = |i: usize| {
            indices.get(i).and_then(|&index| positions.get(index as usize))
                .map(|p| p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() }))
                .ok_or("编辑面的角引用无效")
        };
        let mut ring = HashMap::new();
        for (v, &corner) in face.boundary.iter().enumerate() {
            if !face.triangles.contains(&(corner / 3)) || ring.insert(key(corner)?, v).is_some() {
                return Err("编辑面边界重复或越界".into());
            }
        }
        // 消掉反向内部边，剩余有向边必须精确等于边界。禁止错配面、重复消费和反向三角。
        let mut edges = HashSet::new();
        for &triangle in &face.triangles {
            if triangle >= indices.len() / 3 || !claimed.insert((face.primitive, triangle)) {
                return Err("编辑面包含无效或重复三角".into());
            }
            let vertex = |i| ring.get(&key(i)?).copied().ok_or("三角顶点未出现在边界");
            let i = triangle * 3;
            let (a, b, c) = (vertex(i)?, vertex(i+1)?, vertex(i+2)?);
            for (u, v) in [(a,b), (b,c), (c,a)] {
                if u == v || (!edges.remove(&(v,u)) && !edges.insert((u,v))) {
                    return Err("编辑面存在退化或重叠的有向边".into());
                }
            }
        }
        if edges.len() != n || !(0..n).all(|i| edges.contains(&(i,(i+1)%n))) {
            return Err("编辑面与实际三角不匹配".into());
        }
    }
    Ok(())
}

pub(super) fn decode(data: &Value, parts: &[Primitive], hash: &str) -> Result<Vec<EditFace>, String> {
    if data["version"] != 1 || data["hash"].as_str() != Some(hash) {
        return Err("网格的编辑拓扑已过期".into());
    }
    let mut faces = Vec::new();
    for value in data["faces"].as_array().ok_or("编辑面数组无效")? {
        let read = |name: &str| value[name].as_array().ok_or("编辑面索引无效")?.iter()
            .map(index_value).collect::<Result<Vec<_>, _>>();
        faces.push(EditFace { primitive: index_value(&value["primitive"])?,
            triangles: read("triangles")?, boundary: read("boundary")? });
    }
    validate(&faces, parts, None)?;
    Ok(faces)
}


/// 只把所有相邻面都反对的方向视为翻转。硬边分角独立判断，平滑顶点不必贴合同一个面的法线。
fn bad_normals(positions: &[Vec3], indices: &[u32], data: Option<&super::accessor::AttributeData>,
    output: &mut Vec<(usize, usize)>, primitive: usize, cancel: &AtomicBool) -> Result<(), String> {
    let mut incident = vec![0u8; positions.len()];
    // 归一化整数分量有半个量化步长误差，三维长度容差取误差向量的模。
    let tolerance = match data.map(|d| d.component_type) {
        Some(5120) => 3f64.sqrt() / (2. * 127.),
        Some(5122) => 3f64.sqrt() / (2. * 32767.),
        _ => f64::from(f32::EPSILON.sqrt()),
    };
    for (index, tri) in indices.chunks_exact(3).enumerate() {
        if index % 4096 == 0 { check_cancel(Some(cancel))?; }
        let [Some(a),Some(b),Some(c)] = [tri[0],tri[1],tri[2]].map(|i| positions.get(i as usize).map(|p| p.as_dvec3()))
            else { return Err("法线检查的原三角索引越界".into()); };
        let Some(normal) = (b-a).cross(c-a).try_normalize() else { continue; };
        for &v in tri {
            let i = v as usize;
            if incident[i] == 2 { continue; }
            incident[i] = 1;
            let Some(data) = data else { continue; };
            let row = data.element(i)?;
            let [Ok(x),Ok(y),Ok(z)] = [0,1,2].map(|j| data.component(row,j)) else { continue; };
            let authored = bevy::math::DVec3::new(x,y,z);
            if (authored.length() - 1.).abs() <= tolerance && normal.dot(authored) >= -tolerance {
                incident[i] = 2;
            }
        }
    }
    output.extend(incident.iter().enumerate().filter_map(|(i, &state)| (state == 1).then_some((primitive, i))));
    Ok(())
}

impl GlbStructure {
    pub(super) fn polygon_parts(&self, mesh: usize) -> Result<Vec<Primitive>, String> {
        (0..self.primitive_count_for_mesh(mesh)?).map(|p| self.primitive_geometry_for_mesh(mesh, p)).collect()
    }

    pub(super) fn checked_faces(&self, mesh: usize) -> Result<Vec<EditFace>, String> {
        let Some(data) = self.json["meshes"][mesh]["extras"].get(KEY) else { return Ok(vec![]); };
        let parts = self.polygon_parts(mesh)?;
        decode(data, &parts, &digest(&parts))
    }

    /// 位置手势不改索引。先校验旧版本，再随新坐标刷新摘要，普通网格与蒙皮分片共用此路径。
    pub(super) fn update_position_metadata(&self, index: usize, mesh: &mut Value,
        edits: &[super::PrimitivePositionEdit<'_>], cancel: Option<&AtomicBool>) -> Result<(), String>
    {
        let Some(extras) = mesh.get_mut("extras").and_then(Value::as_object_mut) else { return Ok(()); };
        if !extras.contains_key(KEY) && !extras.contains_key(super::seams::KEY) { return Ok(()); }
        let mut parts = (0..self.primitive_count_for_mesh(index)?)
            .map(|p| self.primitive_geometry_for_mesh_inner(index, p, cancel)).collect::<Result<Vec<_>, _>>()?;
        let old = digest_checked(&parts, cancel)?;
        let faces = extras.get(KEY).and_then(|data| decode(data, &parts, &old).ok());
        if faces.is_none() { extras.remove(KEY); }
        if extras.get(super::seams::KEY).is_some_and(|s| super::seams::decode(s, &parts, &old).is_err()) {
            extras.remove(super::seams::KEY);
        }
        for edit in edits {
            check_cancel(cancel)?;
            parts[edit.primitive].0.copy_from_slice(edit.positions);
        }
        if let Some(faces) = faces { validate(&faces, &parts, cancel)?; }
        let hash = digest_checked(&parts, cancel)?;
        for key in [KEY, super::seams::KEY] {
            if let Some(data) = extras.get_mut(key) { data["hash"] = json!(hash); }
        }
        Ok(())
    }

    /// UV 视图与正式建模共用已解码的图元和一次摘要，不为读取缝线遍历其余顶点属性。
    pub(super) fn mesh_editing_metadata(&self, mesh: usize, parts: &[Primitive])
        -> Result<MeshEditingData, String> {
        let source = object_at(&self.json, "meshes", mesh)?;
        let mut result = MeshEditingData::default();
        let extras = &source["extras"];
        let hash = std::cell::LazyCell::new(|| digest(parts));
        if let Some(data) = extras.get(KEY) {
            match decode(data, parts, &hash) {
                Ok(faces) => result.faces = faces,
                Err(_) => result.stale = true,
            }
        }
        if let Some(data) = extras.get(super::seams::KEY) {
            match super::seams::decode(data, parts, &hash) {
                Ok(edges) => result.seams = edges,
                Err(_) => result.stale = true,
            }
        }
        Ok(result)
    }

    /// 冻结时复用已解码位置与索引。任意角通道（包括形态与蒙皮）不同都不能消掉公共边。
    pub fn mesh_editing_data(&self, mesh: usize, parts: &[Primitive], cancel: &AtomicBool)
        -> Result<MeshEditingData, String> {
        let mut result = self.mesh_editing_metadata(mesh, parts)?;
        let source = object_at(&self.json, "meshes", mesh)?;
        match self.read_modifiers(source, Some(cancel)) {
            Ok(options) => result.modifiers = options,
            Err(_) => {
                check_cancel(Some(cancel))?;
                result.modifiers_stale = true;
            }
        }
        for (part, (positions, _)) in parts.iter().enumerate() {
            check_cancel(Some(cancel))?;
            let primitive = object_at(source, "primitives", part)?;
            let normal = primitive["attributes"].get("NORMAL").map(index_value).transpose()?;
            let mut authored = normal.map(|id| self.read_vertex_accessor_cancellable(id, cancel)).transpose()?;
            if authored.as_ref().is_some_and(|data| data.count != positions.len() || data.dimensions != 3) {
                return Err("顶点法线数量或维度无效".into());
            }
            bad_normals(positions, &parts[part].1, authored.as_ref(), &mut result.bad_normals, part, cancel)?;
            let mut classes = vec![0usize; positions.len()];
            for attrs in std::iter::once(&primitive["attributes"]).chain(list(primitive, "targets")?) {
                for accessor in attrs.as_object().ok_or("图元属性无效")?.values() {
                    let index = index_value(accessor)?;
                    let values = match authored.take_if(|_| Some(index) == normal) {
                        Some(values) => values,
                        None => self.read_vertex_accessor_cancellable(index, cancel)?,
                    };
                    if values.count != positions.len() { return Err("图元属性角数量不匹配".into()); }
                    let mut ids = HashMap::new();
                    for (i, class) in classes.iter_mut().enumerate() {
                        if i % 4096 == 0 { check_cancel(Some(cancel))?; }
                        *class = *ids.entry((*class, values.element(i)?)).or_insert(i);
                    }
                    if ids.len() == positions.len() { break; }
                }
            }
            result.corner_classes.push(classes);
        }
        Ok(result)
    }

    /// 一次操作即使没有改变顶点和三角，也可能改变编辑面；共享 mesh 此时同样写时复制。
    pub fn set_edit_faces(&mut self, node: usize, faces: &[EditFace]) -> Result<bool, String> {
        self.set_edit_faces_checked(node, faces, None)
    }

    pub(super) fn set_edit_faces_checked(&mut self, node: usize, faces: &[EditFace], cancel: Option<&AtomicBool>)
        -> Result<bool, String> {
        let index = self.node(node)?.mesh.ok_or("节点没有可编辑网格")?;
        let data = if faces.is_empty() {
            None
        } else {
            let parts = (0..self.primitive_count_for_mesh(index)?)
                .map(|p| self.primitive_geometry_for_mesh_inner(index, p, cancel)).collect::<Result<Vec<_>, _>>()?;
            validate(faces, &parts, cancel)?;
            let hash = digest_checked(&parts, cancel)?;
            let mut encoded = Vec::with_capacity(faces.len());
            for f in faces {
                check_cancel(cancel)?;
                encoded.push(json!({"primitive":f.primitive, "triangles":f.triangles, "boundary":f.boundary}));
            }
            let mut data = json!({"version":1, "hash":hash});
            data["faces"] = Value::Array(encoded);
            Some(data)
        };
        self.publish_mesh_extra(node, index, KEY, data)
    }

    /// 接缝和分组共用元数据发布。无实际变化时不能为共享实例分离网格。
    pub(super) fn publish_mesh_extra(&mut self, node: usize, index: usize, key: &str, data: Option<Value>)
        -> Result<bool, String> {
        let source = object_at(&self.json, "meshes", index)?;
        if source["extras"].get(key) == data.as_ref() { return Ok(false); }
        let mut mesh = source.clone();
        if mesh["extras"].is_null() { mesh["extras"] = json!({}); }
        let extras = mesh["extras"].as_object_mut().ok_or("网格 extras 不是对象，无法安全保留其他编辑数据")?;
        if let Some(data) = data {
            // 仅合并三角面或标缝不会改 BIN。外部留下的另一类旧摘要也不能跟随新映射发布。
            let other = if key == KEY { super::seams::KEY } else { KEY };
            if extras.get(other).is_some_and(|v| v["hash"] != data["hash"] || v["version"] != 1) {
                extras.remove(other);
            }
            extras.insert(key.into(), data);
        } else { extras.remove(key); }
        let shared = self.mesh_is_shared(index)?;
        publish_node_mesh(&mut self.json, node, index, mesh, shared)?;
        Ok(true)
    }

    /// 立方体、平面以及从场景内置对象首次转换的网格，沿用 SDK 写入的实际三角顺序。
    pub fn set_author_topology(&mut self, node: usize, geometry: &EditableMeshGeometry) -> Result<(), String> {
        let mut faces = Vec::new();
        let mut start = 0;
        for (id, face) in geometry.faces().iter().enumerate() {
            let triangles = geometry.face_triangles(id).ok_or("作者面缺少三角")?;
            if triangles.len() > 1 {
                let boundary = face.indices().iter().map(|&v| {
                    triangles.iter().flatten().position(|&p| p == v as usize).map(|offset| 3*start + offset)
                        .ok_or("作者面缺少边界角")
                }).collect::<Result<_, _>>()?;
                faces.push(EditFace { primitive: 0, triangles: (start..start+triangles.len()).collect(), boundary });
            }
            start += triangles.len();
        }
        self.set_edit_faces(node, &faces)?;
        Ok(())
    }
}
