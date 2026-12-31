//! 只读统计与文件树共用目录解析器。按原编号计数，不展开树行、读取 BIN 或解析纹理像素。

use super::{Document, active, properties};
use feathrise_editor_animation_model::data::{visit_material_textures, visit_texture_images};
use feathrise_editor_assets::files::CancelRead;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{io::BufReader, sync::atomic::AtomicBool};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Primitive {
    #[serde(flatten)]
    pub(super) detail: properties::Primitive,
    attributes: Attributes,
    indices: Option<usize>,
}

#[derive(Deserialize, Default)]
struct Attributes {
    #[serde(rename = "POSITION")]
    position: Option<usize>,
}

/// 所有数字都来自文件目录。网格定义与按节点展开的工作量是两种口径，均不代表渲染帧。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelStatistics {
    pub scenes: usize,
    pub nodes: usize,
    pub meshes: usize,
    pub skins: usize,
    pub clips: usize,
    pub channels: usize,
    pub joints: usize,
    pub skinned_nodes: usize,
    pub mesh_nodes: usize,
    pub shared_meshes: usize,
    pub unused_meshes: usize,
    pub position_vertices: u64,
    pub definitions: Geometry,
    pub instances: Geometry,
    pub materials: Usage,
    pub textures: Usage,
    pub images: Usage,
    pub largest_mesh: Option<(usize, u64)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub primitives: u64,
    pub indexed: u64,
    pub vertices: u64,
    pub indices: u64,
    pub triangles: u64,
    pub lines: u64,
    pub points: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub total: usize,
    pub referenced: usize,
    pub shared: usize,
    pub references: usize,
}

/// 只缓存摘要与目录内容指纹，属性任务不持有或析构整棵树。文件大小另从这次打开的句柄取得。
pub struct DiskSummary {
    digest: [u8; 32],
    result: Result<ModelStatistics, String>,
}

fn digest(bytes: &[u8], cancel: &AtomicBool) -> Result<[u8; 32], String> {
    let mut hash = Sha256::new();
    for chunk in bytes.chunks(64 * 1024) {
        active(cancel)?;
        hash.update(chunk);
    }
    Ok(hash.finalize().into())
}

pub(super) fn parse_directory(bytes: impl std::io::Read, cancel: &AtomicBool) -> Result<Document, String> {
    active(cancel)?;
    // 大型 extras 和内嵌 URI 也可在缓冲区边界取消，不在逐字节解析时轮询原子标志。
    let input = BufReader::new(CancelRead { inner: bytes, cancelled: Some(cancel) });
    serde_json::from_reader(input).map_err(|error| format!("GLB 结构解析失败：{error}"))
}

impl DiskSummary {
    /// 文件树和引用诊断须来自同一份 JSON。复用建树时的摘要，不能在主帧重读目录。
    pub fn matches_json(&self, digest: &[u8; 32]) -> bool { &self.digest == digest }

    pub(super) fn new(bytes: &[u8], document: &Document, cancel: &AtomicBool) -> Result<Self, String> {
        let digest = digest(bytes, cancel)?;
        let result = summarize(document, cancel).map_err(summary_error);
        active(cancel)?;
        Ok(Self { digest, result })
    }
}

// 扩展名由资产作者提供，错误回执也沿用树标题的显示预算，避免把超长字段交给主帧排版。
fn summary_error(error: String) -> String {
    super::presentation::caption(&error).collect()
}

/// 已挂载的目录可能是草稿或热更前的版本。只复用逐字节匹配的 JSON 摘要，无目录时不构建树行。
pub fn model_statistics(
    bytes: &[u8], cached: Option<&DiskSummary>, cancel: &AtomicBool,
) -> Result<ModelStatistics, String> {
    active(cancel)?;
    if let Some(summary) = cached && summary.matches_json(&digest(bytes, cancel)?) {
        active(cancel)?;
        return summary.result.clone();
    }
    parse_directory(bytes, cancel).and_then(|doc| summarize(&doc, cancel)).map_err(summary_error)
}

impl Geometry {
    fn add(&mut self, other: &Self, times: u64) -> Result<(), String> {
        let accumulate = |value: &mut u64, part: u64| -> Result<(), String> {
            *value = part.checked_mul(times).and_then(|n| value.checked_add(n))
                .ok_or("GLB 几何合计超出 64 位计数范围")?;
            Ok(())
        };
        accumulate(&mut self.primitives, other.primitives)?;
        accumulate(&mut self.indexed, other.indexed)?;
        accumulate(&mut self.vertices, other.vertices)?;
        accumulate(&mut self.indices, other.indices)?;
        accumulate(&mut self.triangles, other.triangles)?;
        accumulate(&mut self.lines, other.lines)?;
        accumulate(&mut self.points, other.points)
    }
}

impl Primitive {
    fn geometry(&self, document: &Document, positions: &mut [bool], unique: &mut u64) -> Result<Geometry, String> {
        let position = self.attributes.position.ok_or("缺少 attributes/POSITION")?;
        let vertex = document.accessors.get(position)
            .ok_or_else(|| format!("attributes/POSITION → accessors[{position}] 越界"))?;
        // 与动画模型的网格读取器一致，量化的位置也可计数，不按 float 字节数推顶点。
        let vertices = vertex.count.filter(|&n| n > 0 && vertex.shape == "VEC3"
            && matches!(vertex.component, Some(5120 | 5121 | 5122 | 5123 | 5126)))
            .ok_or_else(|| format!("POSITION → accessors[{position}] 需要非空浮点或量化 VEC3"))?;
        if !std::mem::replace(&mut positions[position], true) {
            *unique = unique.checked_add(vertices).ok_or("POSITION 顶点合计溢出")?;
        }
        let mut result = Geometry { primitives: 1, vertices, ..Geometry::default() };
        let elements = if let Some(index) = self.indices {
            let indices = document.accessors.get(index)
                .ok_or_else(|| format!("indices → accessors[{index}] 越界"))?;
            result.indexed = 1;
            result.indices = indices.count.filter(|&n| n > 0 && indices.shape == "SCALAR"
                && matches!(indices.component, Some(5121 | 5123 | 5125)))
                .ok_or_else(|| format!("indices → accessors[{index}] 需要非空无符号标量"))?;
            result.indices
        } else { vertices };
        // glTF 省略 mode 时使用三角列表。条带和扇形按装配规则估算，退化面未剔除。
        match self.detail.mode.unwrap_or(4) {
            0 => result.points = elements,
            1 if elements % 2 == 0 => result.lines = elements / 2,
            2 if elements >= 2 => result.lines = elements,
            3 if elements >= 2 => result.lines = elements - 1,
            4 if elements % 3 == 0 => result.triangles = elements / 3,
            5 | 6 if elements >= 3 => result.triangles = elements - 2,
            mode => return Err(format!("mode {mode} 与元素数 {elements} 无法组成有效拓扑")),
        }
        Ok(result)
    }
}

/// 每项只需区分零次、一次和多次。单个索引被大量复用时也不保存使用者列表。
struct Uses {
    seen: Vec<u8>,
    counts: Usage,
}

impl Uses {
    fn new(total: usize) -> Self {
        Self { seen: vec![0; total], counts: Usage { total, ..Usage::default() } }
    }

    fn record(&mut self, index: usize) -> Result<(), String> {
        let count = self.seen.get_mut(index).ok_or_else(|| format!("引用 {index} 越界，共 {} 项", self.counts.total))?;
        self.counts.references += 1;
        match *count {
            0 => self.counts.referenced += 1,
            1 => self.counts.shared += 1,
            _ => return Ok(()),
        }
        *count += 1;
        Ok(())
    }
}

fn summarize(doc: &Document, cancel: &AtomicBool) -> Result<ModelStatistics, String> {
    active(cancel)?;
    let mut stats = ModelStatistics {
        scenes: doc.scenes.len(), nodes: doc.nodes.len(), meshes: doc.meshes.len(),
        skins: doc.skins.len(), clips: doc.animations.len(), ..ModelStatistics::default()
    };
    let mut instances = vec![0_u64; stats.meshes];
    // 直接遍历节点表，跨多个 scene 出现的节点、树行折叠和重复摆放都不会放大文件统计。
    for (i, node) in doc.nodes.iter().enumerate() {
        active(cancel)?;
        if let Some(mesh) = node.mesh {
            *instances.get_mut(mesh).ok_or_else(|| format!("nodes[{i}]/mesh → meshes[{mesh}] 越界"))? += 1;
            stats.mesh_nodes += 1;
        }
        if let Some(skin) = node.skin {
            if skin >= stats.skins { return Err(format!("nodes[{i}]/skin → skins[{skin}] 越界")); }
            stats.skinned_nodes += 1;
        }
        for &child in &node.children {
            active(cancel)?;
            if child >= stats.nodes { return Err(format!("nodes[{i}]/children → nodes[{child}] 越界")); }
        }
    }
    if let Some(scene) = doc.scene && scene >= stats.scenes {
        return Err(format!("scene → scenes[{scene}] 越界"));
    }
    for (i, scene) in doc.scenes.iter().enumerate() {
        active(cancel)?;
        for &node in &scene.nodes {
            active(cancel)?;
            if node >= stats.nodes { return Err(format!("scenes[{i}]/nodes → nodes[{node}] 越界")); }
        }
    }

    let mut positions = vec![false; doc.accessors.len()];
    let mut materials = Uses::new(doc.materials.len());
    for (mesh, (item, times)) in doc.meshes.iter().zip(instances).enumerate() {
        active(cancel)?;
        if item.primitives.is_empty() { return Err(format!("meshes[{mesh}] 缺少图元")); }
        stats.shared_meshes += usize::from(times > 1);
        stats.unused_meshes += usize::from(times == 0);
        let mut geometry = Geometry::default();
        for (p, primitive) in item.primitives.iter().enumerate() {
            active(cancel)?;
            let location = |error: String| format!("meshes[{mesh}]/primitives[{p}] · {error}");
            if let Some(material) = primitive.detail.material {
                materials.record(material).map_err(|e| location(format!("material · {e}")))?;
            }
            let part = primitive.geometry(doc, &mut positions, &mut stats.position_vertices).map_err(location)?;
            geometry.add(&part, 1).map_err(location)?;
        }
        // 按网格汇总后乘节点数，共享同一高面数模型时也只扫描一次图元表。
        stats.definitions.add(&geometry, 1)?;
        stats.instances.add(&geometry, times)?;
        let triangles = geometry.triangles * times; // 上一行已对该乘积和总和检查溢出。
        if triangles > stats.largest_mesh.map_or(0, |(_, n)| n) {
            stats.largest_mesh = Some((mesh, triangles));
        }
    }
    stats.materials = materials.counts;
    let mut textures = Uses::new(doc.textures.len());
    for (i, material) in doc.materials.iter().enumerate() {
        active(cancel)?;
        visit_material_textures(material, |field, texture| {
            textures.record(texture).map_err(|e| format!("{field} → textures · {e}"))
        }).map_err(|e| format!("materials[{i}] · {e}"))?;
    }
    stats.textures = textures.counts;
    let mut images = Uses::new(doc.images.len());
    for (i, texture) in doc.textures.iter().enumerate() {
        active(cancel)?;
        if let Some(sampler) = texture.get("sampler")
            && sampler.as_u64().is_none_or(|index| index >= doc.samplers.len() as u64)
        {
            return Err(format!("textures[{i}]/sampler 引用无效"));
        }
        visit_texture_images(texture, |field, image| {
            images.record(image).map_err(|e| format!("{field} → images · {e}"))
        }).map_err(|e| format!("textures[{i}] · {e}"))?;
    }
    stats.images = images.counts;
    let mut joints = vec![false; stats.nodes];
    for (i, skin) in doc.skins.iter().enumerate() {
        active(cancel)?;
        if let Some(root) = skin.skeleton && root >= stats.nodes {
            return Err(format!("skins[{i}]/skeleton → nodes[{root}] 越界"));
        }
        if let Some(index) = skin.inverse_bind && index >= doc.accessors.len() {
            return Err(format!("skins[{i}]/inverseBindMatrices → accessors[{index}] 越界"));
        }
        for &joint in &skin.joints {
            active(cancel)?;
            let seen = joints.get_mut(joint).ok_or_else(|| format!("skins[{i}]/joints → nodes[{joint}] 越界"))?;
            stats.joints += usize::from(!std::mem::replace(seen, true));
        }
    }
    for (i, clip) in doc.animations.iter().enumerate() {
        active(cancel)?;
        for (j, sampler) in clip.samplers.iter().enumerate() {
            active(cancel)?;
            if sampler.input >= doc.accessors.len() || sampler.output.is_none_or(|a| a >= doc.accessors.len()) {
                return Err(format!("animations[{i}]/samplers[{j}] 输入或输出访问器无效"));
            }
        }
        for (j, channel) in clip.channels.iter().enumerate() {
            active(cancel)?;
            if channel.sampler.is_none_or(|s| s >= clip.samplers.len()) {
                return Err(format!("animations[{i}]/channels[{j}]/sampler 引用无效"));
            }
            if let Some(node) = channel.target.node && node >= stats.nodes {
                return Err(format!("animations[{i}]/channels[{j}]/target/node → nodes[{node}] 越界"));
            }
        }
        stats.channels += clip.channels.len();
    }
    active(cancel)?;
    Ok(stats)
}

#[cfg(test)]
mod tests;
