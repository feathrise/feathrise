//! 面选区的 GLB 表面编辑。新材质和 UV 接缝只影响目标节点，共享网格、其他材质和原文件保持原样。

pub(super) mod assignment;
mod unwrap;
mod texture;
#[cfg(test)]
mod tests;

use super::{GlbStructure, accessor::check_cancel, index_field, index_value, list, object_at, publish_node_mesh, push};
use bevy::prelude::{Mat2, Vec2, Vec3};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, sync::{Arc, atomic::AtomicBool}};

/// 图片已由文件窗口在后台读取并验证。内嵌原始字节，导出后无需保留工程贴图目录。
#[derive(Clone)]
pub enum MeshSurfaceEdit {
    Unwrap,
    UnwrapSeams,
    Pack,
    /// 边引用 (图元号，原始三角索引流中的起始角偏移)，由源网格统一判断同一条几何边。
    Seams { edges: Vec<(usize, usize)>, marked: bool },
    Transform { offset: Vec2, angle: f32, scale: f32 },
    Create { color: [f32; 4], image: Option<Arc<[u8]>> },
    /// 颜色和发光为 sRGB，金属粗糙图使用 glTF 的 G、B 线性通道。
    Nodes { recipe: Value, base: Vec<u8>, factors: Option<Vec<u8>>, emissive: Option<Vec<u8>> },
    Assign(usize),
}

struct Part {
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    selected: BTreeSet<usize>,
    uv: Option<Vec<Vec2>>,
}

impl Part {
    fn corners(&self, face: usize) -> [usize; 3] {
        let start = 3 * face;
        [start, start + 1, start + 2].map(|i| self.indices[i] as usize)
    }
}

type Parts = BTreeMap<usize, Part>;
type Layout = BTreeMap<(usize, usize), [Vec2; 3]>;

impl GlbStructure {
    /// 选面使用 (图元号，原三角号)，不以位置去重。所有图元均通过检查后才发布一笔结构操作。
    pub fn edit_mesh_surface(&mut self, node: usize, expected_mesh: usize, faces: &[(usize, usize)],
        operation: MeshSurfaceEdit) -> Result<bool, String>
    {
        self.edit_mesh_surface_cancellable(node, expected_mesh, faces, operation, &AtomicBool::new(false))
    }

    pub fn edit_mesh_surface_cancellable(&mut self, node: usize, expected_mesh: usize, faces: &[(usize, usize)],
        operation: MeshSurfaceEdit, cancel: &AtomicBool) -> Result<bool, String>
    {
        self.edit_mesh_surface_mapped(node, expected_mesh, faces, operation, cancel, None)
    }

    /// 分材质会拆分或合并图元。需要恢复选区的调用方可接收与多边面、UV 缝同源的新三角编号。
    pub fn edit_mesh_surface_mapped(&mut self, node: usize, expected_mesh: usize, faces: &[(usize, usize)],
        operation: MeshSurfaceEdit, cancel: &AtomicBool, mapped: Option<&mut HashSet<(usize, usize)>>) -> Result<bool, String>
    {
        check_cancel(Some(cancel))?;
        if self.node(node)?.mesh != Some(expected_mesh) { return Err("选中节点的网格已变化".into()); }
        if let MeshSurfaceEdit::Seams { edges, marked } = operation {
            return self.set_uv_seams(node, &edges, marked);
        }
        if faces.is_empty() { return Err("请先选择要编辑的面".into()); }
        let original = object_at(&self.json, "meshes", expected_mesh)?;
        let mut selected = BTreeMap::<usize, BTreeSet<usize>>::new();
        for &(primitive, face) in faces { selected.entry(primitive).or_default().insert(face); }
        let mut parts = Parts::new();
        for (primitive, selected) in selected {
            let source = object_at(original, "primitives", primitive)?;
            let (positions, indices) = self.primitive_geometry_cancellable(node, primitive, cancel)?;
            if selected.last().is_none_or(|&i| i >= indices.len() / 3) { return Err("所选三角面已变化".into()); }
            let uv = self.read_uv(source, positions.len(), cancel)?;
            parts.insert(primitive, Part { positions, indices, selected, uv });
        }
        let mut polygons = self.checked_faces(expected_mesh).unwrap_or_default();
        let mut seams = self.uv_seams(node)?;
        // 表面命令以一张编辑面为单位，不能把半个多边面分配进另一个图元。
        for face in &polygons {
            if let Some(part) = parts.get(&face.primitive) {
                let chosen = face.triangles.iter().filter(|id| part.selected.contains(id)).count();
                if chosen != 0 && chosen != face.triangles.len() { return Err("请完整选择多边面".into()); }
            }
        }
        let mut mesh = original.clone();
        let mut draft = self.json.clone();
        let mut output = self.append_output()?;
        let binary = &mut output.bytes;
        let selection = match operation {
            MeshSurfaceEdit::Create { .. } | MeshSurfaceEdit::Nodes { .. } | MeshSurfaceEdit::Assign(_) => {
                // 双面来源常用于衣摆、发片。换色或换图不能让这些薄面从背面消失。
                let double_sided = || parts.keys().any(|&index| mesh["primitives"][index]["material"].as_u64()
                    .is_some_and(|slot| self.json["materials"][slot as usize]["doubleSided"] == true));
                let material = match operation {
                    MeshSurfaceEdit::Create { color, image } => {
                        add_material(&mut draft, binary, color, image.as_deref(), double_sided())?
                    }
                    MeshSurfaceEdit::Nodes { recipe, base, factors, emissive } => {
                        let id = add_material(&mut draft, binary, [1.; 4], Some(&base), double_sided())?;
                        let slot = &mut draft["materials"][id];
                        slot["name"] = json!(format!("节点材质 {}", id + 1));
                        slot["extras"]["feathriseMaterialNodes"] = recipe;
                        if let Some(bytes) = factors {
                            let texture = add_base_texture(&mut draft, binary, &bytes)?;
                            let pbr = &mut draft["materials"][id]["pbrMetallicRoughness"];
                            pbr["metallicRoughnessTexture"] = json!({"index":texture});
                            pbr["roughnessFactor"] = json!(1.0);
                            pbr["metallicFactor"] = json!(1.0);
                        }
                        if let Some(bytes) = emissive {
                            let texture = add_base_texture(&mut draft, binary, &bytes)?;
                            let slot = &mut draft["materials"][id];
                            slot["emissiveTexture"] = json!({"index":texture});
                            slot["emissiveFactor"] = json!([1.,1.,1.]);
                        }
                        id
                    }
                    MeshSurfaceEdit::Assign(index) => index,
                    _ => unreachable!(),
                };
                let definition = object_at(&draft, "materials", material)?;
                let tex_coord = definition.pointer("/pbrMetallicRoughness/baseColorTexture")
                    .map(|slot| slot.get("texCoord").map(index_value).transpose().map(|i| i.unwrap_or(0))).transpose()?;
                let Some(mapping) = self.assign_material(node, &mut draft, binary, &mut mesh, &parts, material, tex_coord, cancel)?
                    else { return Ok(false); };
                mapping.update(&mut polygons, &mut seams);
                mapped.map(|out| (out, faces.iter().map(|&(p, t)| mapping.triangle(p, t)).collect()))
            }
            MeshSurfaceEdit::Seams { .. } => unreachable!("边标记在读选面前处理"),
            _ => {
                let layout = match operation {
                    MeshSurfaceEdit::Transform { offset, angle, scale } => transform(&parts, offset, angle, scale)?,
                    _ => unwrap::layout(&parts, &polygons, &seams, operation, cancel)?,
                };
                if layout.is_empty() { return Ok(false); }
                let mut changed = false;
                for (index, part) in parts {
                    check_cancel(Some(cancel))?;
                    changed |= self.write_uv(&mut draft, binary, &mut mesh["primitives"][index], index, &part, &layout)?;
                }
                if !changed { return Ok(false); }
                None
            }
        };
        publish_node_mesh(&mut draft, node, expected_mesh, mesh, self.mesh_is_shared(expected_mesh)?)?;
        // 属性、可编辑面与缝引用必须一次采用，任一校验出错都不发布未完成的文档。
        let mut next = self.clone();
        next.adopt_output(draft, output)?;
        next.set_edit_faces(node, &polygons)?;
        next.replace_uv_seams(node, &seams)?;
        check_cancel(Some(cancel))?;
        if let Some((out, triangles)) = selection { *out = triangles; }
        *self = next;
        Ok(true)
    }

    /// 缺少第一套 UV 的图元没有可选岛，不阻塞同一模型上的其他图元。
    pub fn uv_islands(&self, node: usize) -> Result<Vec<Vec<(usize, usize)>>, String> {
        Ok(self.uv_layout(node, &AtomicBool::new(false))?.1)
    }

    /// 视口只解码一次。校验多边面、缝身份和分岛共用原始几何，岛算完后将 UV 所有权交还视口。
    pub fn uv_layout(&self, node: usize, cancel: &AtomicBool)
        -> Result<(Vec<Option<Vec<Vec2>>>, Vec<Vec<(usize, usize)>>), String>
    {
        check_cancel(Some(cancel))?;
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        let primitives = list(object_at(&self.json, "meshes", mesh)?, "primitives")?;
        let mut uv = vec![None; primitives.len()];
        if primitives.iter().all(|data| data["attributes"].get("TEXCOORD_0").is_none()) {
            return Ok((uv, Vec::new()));
        }
        let geometry = (0..primitives.len()).map(|p| self.primitive_geometry_cancellable(node, p, cancel))
            .collect::<Result<Vec<_>, _>>()?;
        let metadata = self.mesh_editing_metadata(mesh, &geometry)?;
        let mut parts = Parts::new();
        for (primitive, (positions, indices)) in geometry.into_iter().enumerate() {
            let uv = self.read_uv(&primitives[primitive], positions.len(), cancel)?;
            if uv.is_none() { continue; }
            let selected = (0..indices.len()/3).collect();
            parts.insert(primitive, Part { positions, indices, selected, uv });
        }
        let groups = unwrap::islands(&parts, &metadata.faces, &metadata.seams, cancel)?;
        for (index, part) in parts { uv[index] = part.uv; }
        Ok((uv, groups))
    }

    fn read_uv(&self, primitive: &Value, count: usize, cancel: &AtomicBool) -> Result<Option<Vec<Vec2>>, String> {
        self.read_uv_layer(primitive, "TEXCOORD_0", count, cancel)
    }

    fn read_uv_layer(&self, primitive: &Value, name: &str, count: usize, cancel: &AtomicBool)
        -> Result<Option<Vec<Vec2>>, String> {
        let Some(uv) = primitive["attributes"].get(name) else { return Ok(None); };
        let attribute = self.read_vertex_accessor_cancellable(index_value(uv)?, cancel)?;
        if attribute.count != count || attribute.dimensions != 2 { return Err("UV 与顶点数量或维度不符".into()); }
        (0..count).map(|index| {
            if index % 4096 == 0 { check_cancel(Some(cancel))?; }
            let bytes = attribute.element(index)?;
            Ok(Vec2::new(attribute.component(bytes, 0)? as f32, attribute.component(bytes, 1)? as f32))
        }).collect::<Result<_, _>>().map(Some)
    }

    /// UV 小窗读取已冻结文档，不在输入帧解析访问器。返回顺序与原图元的顶点序号一致。
    pub fn primitive_uv(&self, node: usize, primitive: usize) -> Result<Option<Vec<Vec2>>, String> {
        self.primitive_uv_cancellable(node, primitive, &AtomicBool::new(false))
    }

    /// 吸色与画笔沿用 UV 视口的分段访问器读取，切换模型时不再解码剩余面角。
    pub fn primitive_uv_cancellable(&self, node: usize, primitive: usize, cancel: &AtomicBool) -> Result<Option<Vec<Vec2>>, String> {
        check_cancel(Some(cancel))?;
        let mesh = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        let primitive = object_at(object_at(&self.json, "meshes", mesh)?, "primitives", primitive)?;
        let position = index_field(&primitive["attributes"], "POSITION")?;
        self.read_uv(primitive, index_field(object_at(&self.json, "accessors", position)?, "count")?, cancel)
    }

    fn write_uv(&self, draft: &mut Value, binary: &mut Vec<u8>, primitive: &mut Value, index: usize,
        part: &Part, layout: &Layout) -> Result<bool, String>
    {
        // 每个源顶点的首个 UV 沿用原号。只有相邻面要求不同 UV 时，才为接缝复制该顶点的所有属性。
        let mut uv = part.uv.clone().unwrap_or_else(|| vec![Vec2::ZERO; part.positions.len()]);
        let mut vertices = (0..uv.len()).collect::<Vec<_>>();
        let mut indices = part.indices.clone();
        let mut seen = vec![false; uv.len()];
        let mut seam = HashMap::new();
        for (face, corners) in indices.chunks_exact_mut(3).enumerate() {
            let output = layout.get(&(index, face));
            for (k, corner) in corners.iter_mut().enumerate() {
                let old = *corner as usize;
                let next = output.map_or_else(|| part.uv.as_ref().map_or(Vec2::ZERO, |uv| uv[old]), |uv| uv[k]);
                if !next.is_finite() { return Err("UV 超出浮点范围".into()); }
                if !seen[old] {
                    seen[old] = true;
                    uv[old] = next;
                } else if uv[old] != next {
                    let position = *seam.entry((old, next.to_array().map(f32::to_bits))).or_insert_with(|| {
                        vertices.push(old);
                        uv.push(next);
                        uv.len() - 1
                    });
                    *corner = u32::try_from(position).map_err(|_| "UV 拆点超出 glTF 索引范围")?;
                }
            }
        }
        if part.uv.as_ref() == Some(&uv) { return Ok(false); }
        let position = index_field(&primitive["attributes"], "POSITION")?;
        if vertices.len() != part.positions.len() {
            self.remap_part(draft, binary, primitive, &vertices, &indices, |base,name| base && name == "TEXCOORD_0")?;
        }
        self.append_uv_layer(draft, binary, primitive, position, "TEXCOORD_0", &uv)?;
        Ok(true)
    }

    /// 外部编辑的面角已按全部 UV 层拆分。原有层必须逐项回传，未改坐标继续引用原访问器。
    pub(super) fn write_uv_layers(&self, draft: &mut Value, binary: &mut Vec<u8>, primitive: &mut Value,
        old_count: usize, count: usize, layers: &[Vec<Vec2>], cancel: &AtomicBool) -> Result<bool, String> {
        let attributes = primitive["attributes"].as_object().ok_or("缺少顶点属性")?;
        for name in attributes.keys().filter(|k| k.starts_with("TEXCOORD_")) {
            let layer = name["TEXCOORD_".len()..].parse::<usize>().map_err(|_| "UV 层编号无效")?;
            if layer >= layers.len() || *name != format!("TEXCOORD_{layer}") {
                return Err(format!("无法完整保留 UV 层 {name}"));
            }
        }
        let position = index_field(&primitive["attributes"], "POSITION")?;
        let mut changed = false;
        for (index, uv) in layers.iter().enumerate() {
            check_cancel(Some(cancel))?;
            if uv.len() != count || uv.iter().any(|v| !v.is_finite()) {
                return Err(format!("UV 层 {index} 的坐标无效或数量不符"));
            }
            let name = format!("TEXCOORD_{index}");
            if self.read_uv_layer(primitive, &name, old_count, cancel)?.as_ref() != Some(uv) {
                self.append_uv_layer(draft, binary, primitive, position, &name, uv)?;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn append_uv_layer(&self, draft: &mut Value, binary: &mut Vec<u8>, primitive: &mut Value,
        position: usize, name: &str, uv: &[Vec2]) -> Result<(), String> {
        let old = primitive["attributes"].get(name).map(index_value).transpose()?;
        let values = uv.iter().flat_map(|coord| coord.to_array()).collect::<Vec<_>>();
        let new = self.append_float_attribute(draft, binary, old.unwrap_or(position), &values, 2, false)?;
        if old.is_none() {
            // 只借用位置访问器的编码布局，不能把位置通道的名称和扩展元数据复制到 UV。
            let generated = draft["accessors"][new].as_object_mut().expect("新建访问器");
            generated.remove("name");
            generated.remove("extras");
        }
        primitive["attributes"][name] = json!(new);
        Ok(())
    }

    /// 逐面分材质和 UV 拆点共用严格的角复制，不对颜色、骨骼、归一化整数或形态通道重新插值。
    pub(super) fn remap_part(&self, draft: &mut Value, binary: &mut Vec<u8>, primitive: &mut Value,
        vertices: &[usize], indices: &[u32], replacing: impl Fn(bool, &str) -> bool) -> Result<(), String>
    {
        let source = primitive.clone();
        self.copy_parts(draft, binary, primitive, &[(&source, vertices)], indices, replacing, &AtomicBool::new(false))
    }

    pub(super) fn copy_parts(&self, draft: &mut Value, binary: &mut Vec<u8>, primitive: &mut Value,
        sources: &[(&Value, &[usize])], indices: &[u32], replacing: impl Fn(bool, &str) -> bool,
        cancel: &AtomicBool) -> Result<(), String>
    {
        let attributes = primitive.get_mut("attributes").ok_or("图元缺少顶点属性")?;
        let mut copy = |table: &mut Value, target: Option<usize>| -> Result<(), String> {
            for (name, value) in table.as_object_mut().ok_or("图元属性无效")? {
                if replacing(target.is_none(), name) { continue; }
                let index = index_value(value)?;
                let mut data = Vec::new();
                let mut count = 0;
                let mut layout = None;
                for &(part, vertices) in sources {
                    let attrs = target.map_or(&part["attributes"], |i| &part["targets"][i]);
                    let source = self.read_vertex_accessor_cancellable(index_field(attrs, name)?, cancel)?;
                    layout = Some((source.component_type, source.normalized, source.dimensions));
                    for (i, &v) in vertices.iter().enumerate() {
                        if i % 4096 == 0 { check_cancel(Some(cancel))?; }
                        data.extend_from_slice(source.element(v)?);
                    }
                    count += vertices.len();
                }
                let (ty, normalized, dimensions) = layout.ok_or("图元没有顶点来源")?;
                *value = json!(self.append_attribute_cancellable(draft, binary, index, &data, ty,
                    normalized, dimensions, count, name == "POSITION", cancel)?);
            }
            Ok(())
        };
        copy(attributes, None)?;
        if let Some(targets) = primitive.get_mut("targets") {
            for (i, target) in targets.as_array_mut().ok_or("形态目标无效")?.iter_mut().enumerate() {
                copy(target, Some(i))?;
            }
        }
        primitive["indices"] = json!(super::append_indices_checked(draft, binary, indices, Some(cancel))?);
        primitive["mode"] = json!(4);
        Ok(())
    }
}

fn transform(parts: &Parts, offset: Vec2, angle: f32, scale: f32) -> Result<Layout, String> {
    if !offset.is_finite() || !angle.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return Err("UV 位移、角度须为有限值，缩放须大于零".into());
    }
    let mut layout = Layout::new();
    let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for (&index, part) in parts {
        let uv = part.uv.as_ref().ok_or("选面没有 UV，请先自动展开")?;
        for &face in &part.selected {
            let corners = part.corners(face).map(|i| uv[i]);
            for point in corners {
                min = min.min(point);
                max = max.max(point);
            }
            layout.insert((index, face), corners);
        }
    }
    // 跨多图元使用同一个选区中心，移动不裁切到 0..1，允许使用纹理重复。
    let center = min * 0.5 + max * 0.5;
    let rotation = Mat2::from_angle(angle);
    for triangle in layout.values_mut() {
        for uv in triangle {
            if angle != 0. || scale != 1. { *uv = center + rotation * (*uv - center) * scale; }
            *uv += offset;
        }
    }
    Ok(layout)
}

fn add_material(draft: &mut Value, binary: &mut Vec<u8>, color: [f32; 4], image: Option<&[u8]>,
    double_sided: bool) -> Result<usize, String>
{
    if !color.iter().all(|component| (0.0..=1.0).contains(component)) { return Err("基础色分量须在 0 到 1 之间".into()); }
    let material = list(draft, "materials")?.len();
    let mut definition = json!({"name":format!("材质 {}", material + 1),
        "pbrMetallicRoughness":{"baseColorFactor":color,"metallicFactor":0.0,"roughnessFactor":0.75}});
    if color[3] < 1. { definition["alphaMode"] = json!("BLEND"); }
    if double_sided { definition["doubleSided"] = json!(true); }
    if let Some(bytes) = image {
        let texture = add_base_texture(draft, binary, bytes)?;
        definition["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":texture});
    }
    push(draft, "materials", definition);
    Ok(material)
}

/// 图片材质、节点烘焙与手绘贴图共用一条 GLB 内嵌写入路径。
fn add_base_texture(draft: &mut Value, binary: &mut Vec<u8>, bytes: &[u8]) -> Result<usize, String> {
    let mime = crate::data::external::image_mime("", bytes)
        .filter(|mime| matches!(*mime, "image/png" | "image/jpeg")).ok_or("基础色贴图需要 PNG 或 JPEG 图片")?;
    let image = list(draft, "images")?.len();
    let texture = list(draft, "textures")?.len();
    let view = list(draft, "bufferViews")?.len();
    let offset = binary.len().next_multiple_of(4);
    offset.checked_add(bytes.len()).and_then(|end| u32::try_from(end).ok()).ok_or("GLB 贴图超出 4 GiB 缓冲")?;
    binary.resize(offset, 0);
    binary.extend_from_slice(bytes);
    push(draft, "bufferViews", json!({"buffer":0, "byteOffset":offset, "byteLength":bytes.len()}));
    push(draft, "images", json!({"bufferView":view, "mimeType":mime}));
    push(draft, "textures", json!({"source":image}));
    Ok(texture)
}
