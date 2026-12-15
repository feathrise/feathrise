//! GLB 编辑面只描述现有三角的分组。渲染、蒙皮、材质仍以标准图元和角属性为准。

use super::{GlbStructure, accessor::check_cancel, index_value, list, object_at, publish_node_mesh};
use bevy::prelude::Vec3;
use feathrise_scene_content::{EditableMeshGeometry, MAX_EDITABLE_MESH_FACE_VERTICES};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, sync::atomic::AtomicBool};

pub(super) const KEY: &str = "feathriseTopology";
type Primitive = (Vec<Vec3>, Vec<u32>);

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
    /// 同图元属性完全一致的角具有相同编号。允许仅因导出拆点的相邻三角参加配对。
    pub corner_classes: Vec<Vec<usize>>,
    pub stale: bool,
}

fn digest(parts: &[Primitive]) -> String {
    let mut sha = Sha256::new();
    sha.update((parts.len() as u32).to_le_bytes());
    for (positions, indices) in parts {
        sha.update((positions.len() as u32).to_le_bytes());
        for point in positions {
            for value in point.to_array() { sha.update(value.to_le_bytes()); }
        }
        sha.update((indices.len() as u32).to_le_bytes());
        for index in indices { sha.update(index.to_le_bytes()); }
    }
    sha.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn validate(faces: &[EditFace], parts: &[Primitive]) -> Result<(), String> {
    let mut claimed = HashSet::new();
    for face in faces {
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

fn decode(data: &Value, parts: &[Primitive]) -> Result<Vec<EditFace>, String> {
    if data["version"] != 1 || data["hash"].as_str() != Some(digest(parts).as_str()) {
        return Err("网格的编辑拓扑已过期".into());
    }
    let mut faces = Vec::new();
    for value in data["faces"].as_array().ok_or("编辑面数组无效")? {
        let read = |name: &str| value[name].as_array().ok_or("编辑面索引无效")?.iter()
            .map(index_value).collect::<Result<Vec<_>, _>>();
        faces.push(EditFace { primitive: index_value(&value["primitive"])?,
            triangles: read("triangles")?, boundary: read("boundary")? });
    }
    validate(&faces, parts)?;
    Ok(faces)
}

impl GlbStructure {
    fn polygon_parts(&self, mesh: usize) -> Result<Vec<Primitive>, String> {
        (0..self.primitive_count_for_mesh(mesh)?).map(|p| self.primitive_geometry_for_mesh(mesh, p)).collect()
    }

    pub(super) fn checked_faces(&self, mesh: usize) -> Result<Vec<EditFace>, String> {
        let Some(data) = self.json["meshes"][mesh]["extras"].get(KEY) else { return Ok(vec![]); };
        decode(data, &self.polygon_parts(mesh)?)
    }

    /// 冻结时复用已解码位置与索引。任意角通道（包括形态与蒙皮）不同都不能消掉公共边。
    pub fn mesh_editing_data(&self, mesh: usize, parts: &[Primitive], cancel: &AtomicBool)
        -> Result<MeshEditingData, String> {
        let source = object_at(&self.json, "meshes", mesh)?;
        let mut result = MeshEditingData::default();
        if let Some(data) = source["extras"].get(KEY) {
            match decode(data, parts) {
                Ok(faces) => result.faces = faces,
                Err(_) => result.stale = true,
            }
        }
        for (part, (positions, _)) in parts.iter().enumerate() {
            check_cancel(Some(cancel))?;
            let primitive = object_at(source, "primitives", part)?;
            let mut classes = vec![0usize; positions.len()];
            for attrs in std::iter::once(&primitive["attributes"]).chain(list(primitive, "targets")?) {
                for accessor in attrs.as_object().ok_or("图元属性无效")?.values() {
                    let values = self.read_vertex_accessor_cancellable(index_value(accessor)?, cancel)?;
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
        let index = self.node(node)?.mesh.ok_or("节点没有可编辑网格")?;
        let source = object_at(&self.json, "meshes", index)?;
        let data = if faces.is_empty() {
            if source["extras"].get(KEY).is_none() { return Ok(false); }
            None
        } else {
            let parts = self.polygon_parts(index)?;
            validate(faces, &parts)?;
            let encoded = json!({"version":1, "hash":digest(&parts), "faces":faces.iter().map(|f|
                json!({"primitive":f.primitive, "triangles":f.triangles, "boundary":f.boundary})).collect::<Vec<_>>()});
            if source["extras"][KEY] == encoded { return Ok(false); }
            Some(encoded)
        };
        let mut mesh = source.clone();
        if mesh["extras"].is_null() { mesh["extras"] = json!({}); }
        let extras = mesh["extras"].as_object_mut().ok_or("网格 extras 不是对象，无法安全保留其他编辑数据")?;
        if let Some(data) = data { extras.insert(KEY.into(), data); }
        else { extras.remove(KEY); }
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
