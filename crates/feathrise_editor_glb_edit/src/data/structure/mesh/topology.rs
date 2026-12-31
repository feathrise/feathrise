//! 共用网格建模器按原图元与原顶点身份重建拓扑及其附属属性。

mod skin;
mod extrusion;
mod bevel;
mod foreign;
mod smooth;

use super::super::{GlbStructure, index_field, index_value, list, object_at, publish_node_mesh, push};
use super::{accessor::{AttributeData, check_cancel}, append_indices, append_indices_checked,
    position::{flatten_vec3, same_indices_checked, same_positions_checked}};
use bevy::prelude::{Vec2, Vec3};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::atomic::AtomicBool};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod bevel_tests;

/// 新顶点的属性来源。插值项指向该原图元中的顶点，权重之和必须为一。
#[derive(Clone, Debug, PartialEq)]
pub enum VertexSource {
    Original(usize),
    /// 阵列、内壳和倒角的保留面沿用原角属性。内壳同时反转面朝向与切线手性。
    Offset { source: usize, offset: Vec3, flipped: bool },
    Interpolated(Vec<(usize, f64)>),
    /// 同一次编辑中先插点再平移。偏移只作用于基础位置，不会重复叠加到形态差量上。
    InterpolatedOffset { weights: Vec<(usize, f64)>, offset: Vec3 },
    /// 差集内壁取自反向的来源三角。合并已处理法线和切线，此处只反查有向边，属性仍按原角插值。
    Reversed(Vec<(usize, f64)>),
    /// 镜像复制保留原图元角的 UV、色彩和关节；坐标、方向、形态差值沿局部 X 反射。
    MirroredX(usize),
    /// 焊接时每个几何点贡献一次，跨材质时保留其原图元和原角身份。
    Welded(Vec<(usize, usize)>),
    /// 细分曲面的共享几何插值和独立面角属性分开保存，跨材质与 UV 缝仍有相同的形态和蒙皮。
    Refined { weights: std::sync::Arc<[(usize, usize, f64)]>, corner: Box<VertexSource> },
    /// 平滑着色沿用原顶点和原始索引，仅按工作网格的几何点编号统一重建方向。
    Smooth { source: usize, point: usize },
    /// 重算保留每个原属性角的硬边；手动翻面允许复制选区边界，不能牵连另一侧。
    Recalculated(usize),
    Flipped(usize),
    /// 挤出位置必须明确提供原角来源与偏移；侧壁角还携带独立四角和正面绕序。
    Extruded { source: Box<VertexSource>, offset: Vec3, side: Option<ExtrusionSide> },
    /// 倒角新面的角点保留实际来源图元；同一几何边的其他来源用于验证变形后仍闭合。
    Beveled(Box<BevelCorner>),
}

/// 一个几何角在其原图元内的插值来源，不把不同图元的索引当成同一顶点表。
#[derive(Clone, Debug, PartialEq)]
pub struct PrimitiveVertexSource {
    pub primitive: usize,
    pub weights: Vec<(usize, f64)>,
}

/// 一个独立倒角三角的角；所有三角共享同一平面 UV 参考系。
#[derive(Clone, Debug, PartialEq)]
pub struct BevelCorner {
    /// 新面可离开原表面，保留原角蒙皮和形态。直接切平面倒角时偏移为零。
    pub offset: Vec3,
    pub source: PrimitiveVertexSource,
    pub alternatives: Vec<PrimitiveVertexSource>,
    pub triangle: [u32; 3],
    pub corner: u8,
    pub frame: [Vec3; 3],
}

/// 同一侧壁四个独立角共享索引，分别使用 corner 0..=3。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtrusionSide {
    pub corners: [u32; 4],
    pub corner: u8,
}

/// 同一笔操作可以同时更新多个图元；冻结的原拓扑用于拒绝迟到的后台结果。
pub struct PrimitiveTopologyEdit<'a> {
    pub primitive: usize,
    pub expected_positions: &'a [Vec3],
    pub expected_indices: &'a [u32],
    pub vertices: &'a [VertexSource],
    pub positions: &'a [Vec3],
    pub indices: &'a [u32],
}

impl GlbStructure {
    /// 面分组变化也属于一次完整拓扑操作。纯合并沿用原始访问器，不重新插值或改写 BIN。
    pub fn replace_editable_topology<'a>(
        &mut self, node: usize, mesh: usize, edits: &[PrimitiveTopologyEdit<'_>],
        faces: impl Iterator<Item = &'a super::EditFace>,
    ) -> Result<bool, String> {
        self.replace_editable_topology_cancellable(node, mesh, edits, faces, &AtomicBool::new(false))
    }

    /// 修改器与直接编辑共用同一事务。即使是在最后一批编辑面上取消，也不能发布部分 BIN。
    pub fn replace_editable_topology_cancellable<'a>(
        &mut self, node: usize, mesh: usize, edits: &[PrimitiveTopologyEdit<'_>],
        faces: impl Iterator<Item = &'a super::EditFace>, cancel: &AtomicBool,
    ) -> Result<bool, String> {
        check_cancel(Some(cancel))?;
        // 组成三角和编辑面是一笔事务。即使后者校验失败，也不能只采用前者。
        let mut next = self.clone();
        let changed = next.replace_mesh_topology_checked(node, mesh, edits, None, cancel)?;
        let mut polygons = Vec::new();
        for face in faces {
            check_cancel(Some(cancel))?;
            polygons.push(face.clone());
        }
        let regrouped = next.set_edit_faces_checked(node, &polygons, Some(cancel))?;
        check_cancel(Some(cancel))?;
        if !regrouped && !changed { return Ok(false); }
        *self = next;
        Ok(true)
    }

    /// 所有图元先完成校验和属性重建，再一次性替换文档，任何失败都保留原数据。
    pub fn replace_mesh_topology(
        &mut self,
        node: usize,
        expected_mesh: usize,
        edits: &[PrimitiveTopologyEdit<'_>],
    ) -> Result<bool, String> {
        self.replace_mesh_topology_checked(node, expected_mesh, edits, None, &AtomicBool::new(false))
    }

    /// 输入图元已按全部 UV 层拆好属性角。只替换这些图元的编辑面和缝，其余图元沿用原身份。
    pub fn replace_surface_topology(&mut self, node: usize, mesh: usize, edits: &[PrimitiveTopologyEdit<'_>],
        uv: &[&[Vec<Vec2>]], mut faces: Vec<super::EditFace>, mut seams: Vec<(usize, usize)>,
        cancel: &AtomicBool) -> Result<bool, String> {
        check_cancel(Some(cancel))?;
        let affected = edits.iter().map(|e| e.primitive).collect::<HashSet<_>>();
        if edits.is_empty() || edits.len() != uv.len() || faces.iter().any(|f| !affected.contains(&f.primitive))
            || seams.iter().any(|(p, _)| !affected.contains(p)) {
            return Err("表面编辑的图元、UV、面或接缝引用不一致".into());
        }
        let extras = &object_at(&self.json, "meshes", mesh)?["extras"];
        if extras.get(super::polygons::KEY).is_some() || extras.get(super::seams::KEY).is_some() {
            let old = self.mesh_editing_metadata(mesh, &self.polygon_parts(mesh)?)?;
            if old.stale { return Err("原图元的编辑面或 UV 接缝已过期".into()); }
            faces.extend(old.faces.into_iter().filter(|f| !affected.contains(&f.primitive)));
            seams.extend(old.seams.into_iter().filter(|(p, _)| !affected.contains(p)));
        }
        // 面、UV、接缝和顶点属性指向同一批角。最后一项校验失败也不能留下前几项改动。
        let mut next = self.clone();
        let changed = next.replace_mesh_topology_checked(node, mesh, edits, Some(uv), cancel)?;
        let regrouped = next.set_edit_faces_checked(node, &faces, Some(cancel))?;
        let marked = next.replace_uv_seams(node, &seams)?;
        check_cancel(Some(cancel))?;
        if !changed && !regrouped && !marked { return Ok(false); }
        *self = next;
        Ok(true)
    }

    fn replace_mesh_topology_checked(&mut self, node: usize, expected_mesh: usize,
        edits: &[PrimitiveTopologyEdit<'_>], uv: Option<&[&[Vec<Vec2>]]>, cancel: &AtomicBool) -> Result<bool, String> {
        check_cancel(Some(cancel))?;
        let mesh_index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        if mesh_index != expected_mesh {
            return Err("所选节点的网格已改变，请重新开始编辑".into());
        }
        let original_mesh = object_at(&self.json, "meshes", mesh_index)?;
        let primitives = list(original_mesh, "primitives")?;
        let directions = edits.iter().any(|edit| edit.vertices.iter().any(|v| matches!(v,
            VertexSource::Smooth { .. } | VertexSource::Recalculated(_) | VertexSource::Flipped(_))));
        let mut seen = HashSet::new();
        let mut changed = Vec::new();
        for edit in edits {
            check_cancel(Some(cancel))?;
            if !seen.insert(edit.primitive) {
                return Err("同一图元不能重复提交".into());
            }
            let primitive = primitives.get(edit.primitive).ok_or("所选图元已改变")?;
            let (old, old_indices) = self.primitive_geometry_cancellable(node, edit.primitive, cancel)?;
            if !same_positions_checked(&old, edit.expected_positions, Some(cancel))?
                || !same_indices_checked(&old_indices, edit.expected_indices, Some(cancel))?
            {
                return Err("所选图元的顶点或拓扑已改变，请重新开始编辑".into());
            }
            if edit.positions.is_empty()
                || edit.positions.len() != edit.vertices.len()
                || edit.positions.iter().any(|point| !point.is_finite())
                || edit.indices.is_empty()
                || edit.indices.len() % 3 != 0
                || edit
                    .indices
                    .iter()
                    .any(|&index| index as usize >= edit.positions.len())
            {
                return Err("拓扑输出的顶点或三角索引无效".into());
            }
            // 方向写入由 smooth::prepare 检查来源和绕序，逐角一一对应，无须为每个顶点分配插值表。
            if directions { continue; }
            // 仅改编辑分组时不为每个原顶点分配一份插值权重，也不重算属性。
            if same_positions_checked(&old, edit.positions, Some(cancel))?
                && same_indices_checked(&old_indices, edit.indices, Some(cancel))?
                && edit.vertices.iter().enumerate().all(|(i, source)|
                    matches!(source, VertexSource::Original(index) if *index == i)) {
                continue;
            }
            let bevel = bevel::Bevel::validate(self, primitives, edit, edits)?;
            let mut foreign = edit.vertices.iter().any(|source| matches!(source, VertexSource::Beveled(_) | VertexSource::Welded(_) | VertexSource::Refined { .. }))
                .then(|| foreign::Foreign::new(edit, edits, cancel)).transpose()?;
            if let Some(foreign) = &foreign { foreign.check_schema(primitives, primitive)?; }
            let weights = if let Some(foreign) = &mut foreign { std::mem::take(&mut foreign.weights) } else {
                edit.vertices.iter().map(|source| {
                    check_cancel(Some(cancel))?;
                    source.weights(old.len())
                }).collect::<Result<Vec<_>, _>>()?
            };
            let positions = foreign.as_ref().map_or(old.as_slice(), |foreign| foreign.positions.as_slice());
            let extrusion = extrusion::Extrusion::validate(edit, positions, &weights, edits)?;
            // 细分只重建来源位置和属性。拓扑算子移动新顶点时，来源权重本身不能说明三维方向变换。
            let attributes = &primitive["attributes"];
            if (attributes.get("NORMAL").is_some() || attributes.get("TANGENT").is_some()
                || primitive.get("targets").is_some())
                && edit.vertices.iter().zip(&weights).zip(edit.positions).any(|((vertex, sources), position)| {
                    let mut expected = *position;
                    if matches!(vertex, VertexSource::MirroredX(_)) { expected.x = -expected.x; }
                    let offset = match vertex {
                        VertexSource::Extruded { .. } => return false, // 挤出已逐角核对顶帽和侧壁。
                        VertexSource::Offset { offset, .. } | VertexSource::InterpolatedOffset { offset, .. } => *offset,
                        VertexSource::Beveled(corner) => corner.offset,
                        _ => Vec3::ZERO,
                    };
                    !same_offset_position(positions, sources, offset, expected)
                })
            {
                return Err("拓扑生成的位置与来源不一致，缺少可安全更新方向和形态目标的变换".into());
            }
            changed.push((edit, primitive, weights, extrusion, bevel, foreign));
        }
        if !directions && changed.is_empty() && uv.is_none() { return Ok(false); }
        let shared = self.mesh_is_shared(mesh_index)?;
        let mut mesh = original_mesh.clone();
        let mut draft = self.json.clone();
        let mut output = self.append_output()?;
        let mut binary = &mut output.bytes;
        if let Some(layers) = uv {
            if directions { return Err("方向工具和显式 UV 写入不能共用一笔拓扑改动".into()); }
            let mut wrote_uv = false;
            for (edit, values) in edits.iter().zip(layers) {
                wrote_uv |= self.write_uv_layers(&mut draft, binary, &mut mesh["primitives"][edit.primitive],
                    edit.expected_positions.len(), edit.positions.len(), values, cancel)?;
            }
            if !wrote_uv && changed.is_empty() { return Ok(false); }
        }
        // 方向工具共用角权重和形态方向写入。翻面还要按新绕序恢复缝的起始角。
        if directions {
            if !smooth::write(self, primitives, edits, &mut mesh, &mut draft, binary)? { return Ok(false); }
            if edits.iter().any(|edit| edit.indices != edit.expected_indices) {
                check_cancel(Some(cancel))?;
                self.stage_topology_seams(mesh_index, &mut mesh, edits)?;
            }
            publish_node_mesh(&mut draft, node, mesh_index, mesh, shared)?;
            self.adopt_output(draft, output)?;
            return Ok(true);
        }
        for (edit, primitive, weights, extrusion, bevel, foreign) in changed {
            check_cancel(Some(cancel))?;
            let mirrored = edit.vertices.iter().enumerate().filter_map(|(i, source)|
                matches!(source, VertexSource::MirroredX(_)).then_some(i)).collect::<Vec<_>>();
            let inside = edit.vertices.iter().enumerate().filter_map(|(i, source)|
                matches!(source, VertexSource::Offset { flipped: true, .. }).then_some(i)).collect::<Vec<_>>();
            let refined = edit.vertices.iter().any(|v| matches!(v, VertexSource::Refined { .. }));
            let direction_weights = foreign.as_ref().map(|_| -> Result<_, String> {
                let mut result = Vec::with_capacity(weights.len());
                for (index, vertex) in edit.vertices.iter().enumerate() {
                    check_cancel(Some(cancel))?;
                    result.push(match vertex {
                        VertexSource::Beveled(_) => vec![(0, 1.0)],
                        VertexSource::Refined { corner, .. } => corner.weights(edit.expected_positions.len())?,
                        _ => weights[index].clone(),
                    });
                }
                Ok(result)
            }).transpose()?;
            let original = primitive
                .get("attributes")
                .and_then(Value::as_object)
                .ok_or("图元缺少顶点属性")?;
            let attributes = mesh["primitives"][edit.primitive]["attributes"]
                .as_object_mut()
                .ok_or("图元缺少顶点属性")?;
            let old_position = index_field(
                primitive.get("attributes").ok_or("图元缺少顶点属性")?,
                "POSITION",
            )?;
            let positions = flatten_vec3(edit.positions, Some(cancel))?;
            let position = self.append_edited_position(&mut draft, &mut binary, old_position,
                &positions, true, Some(cancel))?;
            drop(positions);
            attributes.insert("POSITION".into(), json!(position));
            let mut attribute_accessors = original.iter().map(|(name, accessor)| Ok((name.clone(), index_value(accessor)?)))
                .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
            if let Some(foreign) = &foreign {
                for (name, accessor) in foreign.color_accessors(primitives)? {
                    attribute_accessors.entry(name).or_insert(accessor);
                }
            }
            for (name, source_index) in attribute_accessors {
                check_cancel(Some(cancel))?;
                if name == "POSITION" || name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_")
                    || (uv.is_some() && name.starts_with("TEXCOORD_"))
                {
                    continue;
                }
                let source = if original.contains_key(&name) {
                    self.read_vertex_accessor_cancellable(source_index, cancel)?
                } else {
                    let template = self.read_vertex_accessor_cancellable(source_index, cancel)?;
                    white_color(edit.expected_positions.len(), template.dimensions)?
                };
                if source.count != edit.expected_positions.len() {
                    return Err(format!("属性 {name} 的顶点数量与位置不一致"));
                }
                let local = refined && (matches!(name.as_str(), "NORMAL" | "TANGENT") || name.starts_with("TEXCOORD_"));
                let source = if !local && let Some(foreign) = &foreign {
                    foreign.attribute(self, primitives, source, &name, None, bevel.affects_attribute(&name))?
                } else { source };
                let reflect = !mirrored.is_empty() && matches!(name.as_str(), "NORMAL" | "TANGENT");
                let flip = !inside.is_empty() && matches!(name.as_str(), "NORMAL" | "TANGENT");
                let force_float = reflect || flip || extrusion.affects_attribute(&name) || bevel.affects_attribute(&name);
                let attribute_weights = if local || bevel.affects_attribute(&name) {
                    direction_weights.as_deref().unwrap_or(&weights)
                } else { &weights };
                let (component_type, normalized, mut bytes) =
                    interpolate_attribute(&name, &source, attribute_weights, false, force_float, cancel)?;
                extrusion.write_attribute(self, primitive, &name, &source, &weights,
                    edit.positions, &mut bytes)?;
                bevel.write_attribute(&name, source.dimensions, edit.positions, &mut bytes)?;
                if reflect { invert(&mirrored, source.dimensions, &[0, 3], &mut bytes, cancel)?; }
                if flip {
                    let axes: &[usize] = if name == "NORMAL" { &[0, 1, 2] } else { &[3] };
                    invert(&inside, source.dimensions, axes, &mut bytes, cancel)?;
                }
                let index = self.append_attribute_cancellable(
                    &mut draft,
                    &mut binary,
                    source_index,
                    &bytes,
                    component_type,
                    normalized,
                    source.dimensions,
                    edit.positions.len(),
                    false, cancel,
                )?;
                if !original.contains_key(&name) {
                    let accessor = draft["accessors"][index].as_object_mut().expect("新访问器是对象");
                    accessor.remove("name");
                    accessor.remove("extras");
                }
                attributes.insert(name.clone(), json!(index));
                if (name == "NORMAL" && source.dimensions != 3)
                    || (name == "TANGENT" && source.dimensions != 4)
                {
                    return Err(format!("{name} 属性维度无效"));
                }
            }
            skin::write_skin(
                self,
                &mut draft,
                &mut binary,
                original,
                attributes,
                &weights,
                foreign.as_ref().map_or(edit.expected_positions.len(), |foreign| foreign.positions.len()),
                edit.expected_positions.len(),
                foreign.as_ref(), primitives, cancel,
            )?;

            if let Some(targets) = primitive.get("targets") {
                let targets = targets.as_array().ok_or("形态目标无效")?;
                for (target_index, target) in targets.iter().enumerate() {
                    check_cancel(Some(cancel))?;
                    let target = target.as_object().ok_or("形态目标无效")?;
                    let mut names = target.iter().map(|(name, accessor)| Ok((name.clone(), index_value(accessor)?)))
                        .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
                    if let Some(foreign) = &foreign {
                        for (name, accessor) in foreign.target_accessors(primitives, target_index)? {
                            names.entry(name).or_insert(accessor);
                        }
                    }
                    if names.contains_key("POSITION") && (foreign.is_some() || extrusion.affects_morph("NORMAL")) {
                        // 【需求设计】原顶点缺失方向目标时补零；倒角或挤出新面按目标几何重建方向。
                        for name in ["NORMAL", "TANGENT"] {
                            if let Some(accessor) = original.get(name) {
                                names.entry(name.into()).or_insert(index_value(accessor)?);
                            }
                        }
                    }
                    for (name, source_index) in names {
                        check_cancel(Some(cancel))?;
                        let source = if let Some(accessor) = target.get(&name) {
                            self.read_vertex_accessor_cancellable(index_value(accessor)?, cancel)?
                        } else {
                            if !matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
                                return Err(format!("倒角目标缺少自定义形态属性 {name}"));
                            }
                            zero_morph(edit.expected_positions.len())?
                        };
                        if source.count != edit.expected_positions.len() {
                            return Err(format!("形态目标 {name} 的顶点数量不一致"));
                        }
                        if matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") && source.dimensions != 3 {
                            return Err(format!("形态目标 {name} 的维度无效"));
                        }
                        let source = if let Some(foreign) = &foreign {
                            foreign.attribute(self, primitives, source, &name, Some(target_index), false)?
                        } else { source };
                        let reflect = !mirrored.is_empty() && matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT");
                        let flip = !inside.is_empty() && name == "NORMAL";
                        let force_float = reflect || flip || extrusion.affects_morph(&name) || bevel.affects_morph(&name);
                        let attribute_weights = if bevel.affects_morph(&name) || refined && matches!(name.as_str(), "NORMAL" | "TANGENT") {
                            direction_weights.as_deref().unwrap_or(&weights)
                        } else { &weights };
                        let (component_type, normalized, mut bytes) =
                            interpolate_attribute(&name, &source, attribute_weights, true, force_float, cancel)?;
                        if matches!(name.as_str(), "NORMAL" | "TANGENT") {
                            rescale_morph_directions(self, original, &name, attribute_weights, &mut bytes,
                                primitives, foreign.as_ref(), cancel)?;
                            extrusion.write_morph_direction(self, primitive, target, &name,
                                &weights, edit.positions, &mut bytes)?;
                            let position = if let Some(position) = target.get("POSITION") {
                                Some(self.read_vertex_accessor_cancellable(index_value(position)?, cancel)?)
                            } else if foreign.is_some() { Some(zero_morph(edit.expected_positions.len())?) } else { None };
                            let position = position.map(|position| {
                                if let Some(foreign) = &foreign {
                                    foreign.attribute(self, primitives, position, "POSITION", Some(target_index), false)
                                } else { Ok(position) }
                            }).transpose()?;
                            bevel.write_morph(&name, position.as_ref(), &weights, edit.positions, &mut bytes)?;
                        }
                        if reflect { invert(&mirrored, source.dimensions, &[0], &mut bytes, cancel)?; }
                        if flip { invert(&inside, 3, &[0, 1, 2], &mut bytes, cancel)?; }
                        let bounds = name == "POSITION"
                            && object_at(&self.json, "accessors", source_index)?
                                .get("min")
                                .is_some();
                        let index = self.append_attribute_cancellable(
                            &mut draft,
                            &mut binary,
                            source_index,
                            &bytes,
                            component_type,
                            normalized,
                            source.dimensions,
                            edit.positions.len(),
                            bounds, cancel,
                        )?;
                        if !target.contains_key(&name) {
                            // 新增通道仅借用访问器布局，不继承其他通道的名称或自定义元数据。
                            let accessor = draft["accessors"][index].as_object_mut().expect("新访问器是对象");
                            accessor.remove("name");
                            accessor.remove("extras");
                        }
                        mesh["primitives"][edit.primitive]["targets"][target_index]
                            [name.as_str()] = json!(index);
                    }
                }
            }
            // 条带/扇形图元展开后由同一公共建模器输出三角列表。
            let padding = (4 - binary.len() % 4) % 4;
            binary.resize(binary.len() + padding, 0);
            let index = append_indices_checked(&mut draft, &mut binary, edit.indices, Some(cancel))?;
            mesh["primitives"][edit.primitive]["indices"] = json!(index);
            mesh["primitives"][edit.primitive]["mode"] = json!(4);
        }
        check_cancel(Some(cancel))?;
        // 若调用者同时提交了实际面角和缝，直接使用新映射，避免先按旧拓扑推测。
        if uv.is_none() { self.stage_topology_seams(mesh_index, &mut mesh, edits)?; }
        publish_node_mesh(&mut draft, node, mesh_index, mesh, shared)?;
        self.adopt_output(draft, output)?;
        Ok(true)
    }

}

/// 镜像反转 X 分量与切线手性，内壳反转法线与切线手性。形态差量不含手性分量。
fn invert(indices: &[usize], dimensions: usize, axes: &[usize], bytes: &mut [u8], cancel: &AtomicBool) -> Result<(), String> {
    if !matches!(dimensions, 3 | 4) { return Err("方向向量的维度不正确".into()); }
    for &i in indices {
        check_cancel(Some(cancel))?;
        let vector = &mut bytes[i * dimensions * 4..(i + 1) * dimensions * 4];
        for &component in axes.iter().filter(|&&axis| axis < dimensions) {
            let slice = &mut vector[component * 4..component * 4 + 4];
            let value = f32::from_le_bytes(slice.try_into().unwrap());
            slice.copy_from_slice(&(-value).to_le_bytes());
        }
    }
    Ok(())
}

fn zero_morph(count: usize) -> Result<AttributeData, String> {
    let bytes = count.checked_mul(12).ok_or("形态目标数量溢出")?;
    Ok(AttributeData { component_type: 5126, normalized: false, dimensions: 3, count, bytes: vec![0; bytes] })
}

fn white_color(count: usize, dimensions: usize) -> Result<AttributeData, String> {
    if !matches!(dimensions, 3 | 4) { return Err("倒角颜色属性维度无效".into()); }
    let len = count.checked_mul(dimensions).and_then(|value| value.checked_mul(4)).ok_or("颜色数量溢出")?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| "无法分配颜色缓冲")?;
    for _ in 0..count * dimensions { bytes.extend_from_slice(&1.0_f32.to_le_bytes()); }
    Ok(AttributeData { component_type: 5126, normalized: false, dimensions, count, bytes })
}

/// 原角插值和显式偏移均以 f64 核对；只允许按输入分量大小推导的舍入误差。
fn same_offset_position(old: &[Vec3], sources: &[(usize, f64)], offset: Vec3, position: Vec3) -> bool {
    if !offset.is_finite() { return false; }
    (0..3).all(|axis| {
        let delta = f64::from(offset[axis]);
        let (sum, magnitude) = sources.iter().fold((delta, delta.abs()), |(sum, magnitude), &(index, weight)| {
            let term = old[index][axis] as f64 * weight;
            (sum + term, magnitude + term.abs())
        });
        let actual = position[axis] as f64;
        let rounding = (magnitude + actual.abs()) * f32::EPSILON as f64 * 2.0 + f32::from_bits(1) as f64;
        (sum - actual).abs() <= rounding
    })
}

/// 基础法线/切线在插值后会单位化，形态差值必须用相同系数才能保留所有权重下的方向。
fn rescale_morph_directions(
    glb: &GlbStructure,
    attributes: &serde_json::Map<String, Value>,
    name: &str,
    weights: &[Vec<(usize, f64)>],
    bytes: &mut [u8],
    primitives: &[Value],
    foreign: Option<&foreign::Foreign>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if weights.iter().all(|value| value.len() == 1 && value[0].1 == 1.0) {
        return Ok(());
    }
    let index = index_value(attributes.get(name).ok_or_else(|| format!("形态 {name} 缺少基础方向"))?)?;
    let base = glb.read_vertex_accessor_cancellable(index, cancel)?;
    // 跨材质焊接的权重引用扩展角表，基础方向也必须按相同的图元顺序展开。
    let base = if let Some(foreign) = foreign && weights.iter().flatten().any(|&(i, _)| i >= base.count) {
        foreign.attribute(glb, primitives, base, name, None, false)?
    } else { base };
    let dimensions = if name == "NORMAL" { 3 } else { 4 };
    if base.dimensions != dimensions {
        return Err(format!("基础 {name} 的维度无效"));
    }
    for (vertex, sources) in weights.iter().enumerate() {
        check_cancel(Some(cancel))?;
        if sources.len() == 1 && sources[0].1 == 1.0 { continue; }
        let mut sum = [0.0_f64; 3];
        for &(index, weight) in sources {
            let value = base.element(index)?;
            for axis in 0..3 { sum[axis] += base.component(value, axis)? * weight; }
        }
        let length = Vec3::new(sum[0] as f32, sum[1] as f32, sum[2] as f32).length();
        if !length.is_finite() || length == 0.0 {
            return Err(format!("基础 {name} 的插值方向无效"));
        }
        for axis in 0..3 {
            let start = (vertex * 3 + axis) * 4;
            let chunk = bytes.get_mut(start..start + 4).ok_or("形态方向访问器长度无效")?;
            let value = f32::from_le_bytes(chunk.try_into().expect("四字节切片")) / length;
            if !value.is_finite() { return Err("形态方向插值超出浮点范围".into()); }
            chunk.copy_from_slice(&value.to_le_bytes());
        }
    }
    Ok(())
}

impl VertexSource {
    fn weights(&self, count: usize) -> Result<Vec<(usize, f64)>, String> {
        let values = match self {
            Self::Original(index) | Self::MirroredX(index) | Self::Recalculated(index)
            | Self::Flipped(index) | Self::Smooth { source: index, .. }
            | Self::Offset { source: index, .. } => vec![(*index, 1.0)],
            Self::Interpolated(values) | Self::InterpolatedOffset { weights: values, .. }
            | Self::Reversed(values) => values.clone(),
            Self::Extruded { source, .. } => {
                if matches!(source.as_ref(), Self::Extruded { .. }) {
                    return Err("挤出顶点不能嵌套来源".into());
                }
                return source.weights(count);
            }
            Self::Beveled(_) | Self::Welded(_) | Self::Refined { .. } => return Err("新顶点需要解析原图元身份".into()),
        };
        if values.is_empty()
            || values
                .iter()
                .any(|(index, weight)| *index >= count || !weight.is_finite() || *weight < 0.0)
        {
            return Err("新顶点的原图元来源无效".into());
        }
        let sum = values.iter().map(|(_, weight)| weight).sum::<f64>();
        if (sum - 1.0).abs() > 1.0e-9 {
            return Err("新顶点的来源权重之和不为一".into());
        }
        Ok(values
            .into_iter()
            .filter(|(_, weight)| *weight > 0.0)
            .map(|(index, weight)| (index, weight / sum))
            .collect())
    }
}

fn interpolate_attribute(
    name: &str,
    source: &AttributeData,
    weights: &[Vec<(usize, f64)>],
    morph: bool,
    force_float: bool,
    cancel: &AtomicBool,
) -> Result<(usize, bool, Vec<u8>), String> {
    let standard = morph && matches!(name, "POSITION" | "NORMAL" | "TANGENT")
        || !morph
            && (matches!(name, "NORMAL" | "TANGENT")
                || name.starts_with("TEXCOORD_")
                || name.starts_with("COLOR_"));
    let needs_float = standard
        && (force_float || weights
            .iter()
            .any(|value| value.len() != 1 || value[0].1 != 1.0));
    let dimensions = source.dimensions;
    let stride = dimensions
        * if needs_float {
            4
        } else {
            source.component_size()
        };
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(weights.len().checked_mul(stride).ok_or("属性数量溢出")?)
        .map_err(|_| "无法分配属性缓冲")?;
    for values in weights {
        check_cancel(Some(cancel))?;
        if !needs_float {
            let first = source.element(values[0].0)?;
            if !standard
                && values
                    .iter()
                    .skip(1)
                    .any(|(index, _)| source.element(*index).is_ok_and(|other| other != first))
            {
                return Err(format!("属性 {name} 的来源值不同，无法安全插值"));
            }
            bytes.extend_from_slice(first);
            continue;
        }
        let mut result = vec![0.0_f64; dimensions];
        let mut handedness = None;
        for &(index, weight) in values {
            check_cancel(Some(cancel))?;
            let element = source.element(index)?;
            for (component, output) in result.iter_mut().enumerate() {
                let value = source.component(element, component)?;
                if !morph && name == "TANGENT" && component == 3 {
                    if handedness.is_some_and(|old| old != value) {
                        return Err("切线手性跨接缝，无法混合".into());
                    }
                    handedness = Some(value);
                }
                *output += value * weight;
            }
        }
        if !morph && matches!(name, "NORMAL" | "TANGENT") && (values.len() != 1 || values[0].1 != 1.0) {
            if dimensions < 3 {
                return Err(format!("属性 {name} 维度无效"));
            }
            let direction = Vec3::new(result[0] as f32, result[1] as f32, result[2] as f32)
                .try_normalize()
                .ok_or_else(|| format!("属性 {name} 的插值方向无效"))?;
            result[..3].copy_from_slice(&direction.to_array().map(f64::from));
            if name == "TANGENT" && dimensions == 4 {
                result[3] = handedness.ok_or("切线手性缺失")?;
            }
        }
        for value in result {
            let value = value as f32;
            if !value.is_finite() {
                return Err(format!("属性 {name} 插值超出浮点范围"));
            }
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    Ok((
        if needs_float {
            5126
        } else {
            source.component_type
        },
        if needs_float {
            false
        } else {
            source.normalized
        },
        bytes,
    ))
}


impl GlbStructure {
    pub(super) fn append_float_attribute(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        source: usize,
        values: &[f32],
        dimensions: usize,
        bounds: bool,
    ) -> Result<usize, String> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(values.len().checked_mul(4).ok_or("属性数量溢出")?)
            .map_err(|_| "无法为属性分配缓冲")?;
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.append_attribute(
            draft,
            binary,
            source,
            &bytes,
            5126,
            false,
            dimensions,
            values.len() / dimensions,
            bounds,
        )
    }

    pub(super) fn append_attribute(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        source: usize,
        bytes: &[u8],
        component_type: usize,
        normalized: bool,
        dimensions: usize,
        count: usize,
        bounds: bool,
    ) -> Result<usize, String> {
        self.append_attribute_inner(draft, binary, source, bytes, component_type, normalized,
            dimensions, count, bounds, None)
    }

    /// 分片后台事务复用同一写入流程，并在大型复制和包围盒计算中响应取消。
    pub(super) fn append_attribute_cancellable(
        &self, draft: &mut Value, binary: &mut Vec<u8>, source: usize, bytes: &[u8],
        component_type: usize, normalized: bool, dimensions: usize, count: usize,
        bounds: bool, cancel: &AtomicBool,
    ) -> Result<usize, String> {
        self.append_attribute_inner(draft, binary, source, bytes, component_type, normalized,
            dimensions, count, bounds, Some(cancel))
    }

    fn append_attribute_inner(
        &self, draft: &mut Value, binary: &mut Vec<u8>, source: usize, bytes: &[u8],
        component_type: usize, normalized: bool, dimensions: usize, count: usize,
        bounds: bool, cancel: Option<&AtomicBool>,
    ) -> Result<usize, String> {
        check_cancel(cancel)?;
        let original = object_at(&self.json, "accessors", source)?;
        if original
            .get("extensions")
            .and_then(Value::as_object)
            .is_some_and(|extensions| !extensions.is_empty())
        {
            return Err("顶点访问器包含未知扩展，无法安全重建".into());
        }
        let layout = match dimensions {
            1 => "SCALAR",
            2 => "VEC2",
            3 => "VEC3",
            4 => "VEC4",
            _ => return Err("顶点属性维度无效".into()),
        };
        let padding = (4 - binary.len() % 4) % 4;
        let start = binary.len().checked_add(padding).ok_or("属性偏移溢出")?;
        let data = AttributeData {
            component_type, normalized: false, dimensions, count, bytes: Vec::new(),
        };
        let width = data.component_size() * dimensions;
        if width.checked_mul(count) != Some(bytes.len()) {
            return Err("顶点属性数据长度无效".into());
        }
        // 【功能设计】保留量化原分量时，也必须给小于四字节对齐的顶点行补齐步长。
        let stride = width.next_multiple_of(4);
        let size = stride.checked_mul(count).ok_or("属性长度溢出")?;
        start
            .checked_add(size)
            .and_then(|length| u32::try_from(length).ok())
            .ok_or("GLB 缓冲超过 4 GiB")?;
        binary
            .try_reserve(padding + size)
            .map_err(|_| "无法分配 GLB 属性缓冲")?;
        binary.resize(start, 0);
        if stride == width {
            for block in bytes.chunks(1024 * 1024) {
                check_cancel(cancel)?;
                binary.extend_from_slice(block);
            }
        } else {
            while binary.len() < start + size {
                check_cancel(cancel)?;
                binary.resize(binary.len().saturating_add(1024 * 1024).min(start + size), 0);
            }
            for (slot, (destination, element)) in binary[start..].chunks_exact_mut(stride).zip(bytes.chunks_exact(width)).enumerate() {
                if slot % 4096 == 0 { check_cancel(cancel)?; }
                destination[..width].copy_from_slice(element);
            }
        }
        let view = list(draft, "bufferViews")?.len();
        let mut view_definition = json!({"buffer":0,"byteOffset":start,"byteLength":size,"target":34962});
        if stride != width {
            view_definition["byteStride"] = json!(stride);
        }
        push(
            draft,
            "bufferViews",
            view_definition,
        );
        let mut accessor =
            json!({"bufferView":view,"componentType":component_type,"count":count,"type":layout});
        if normalized {
            accessor["normalized"] = json!(true);
        }
        for key in ["name", "extras"] {
            if let Some(value) = original.get(key) {
                accessor[key] = value.clone();
            }
        }
        if bounds {
            let mut min = vec![f64::INFINITY; dimensions];
            let mut max = vec![f64::NEG_INFINITY; dimensions];
            for (slot, element) in bytes.chunks_exact(width).enumerate() {
                if slot % 4096 == 0 { check_cancel(cancel)?; }
                for component in 0..dimensions {
                    let value = data.component(element, component)?;
                    min[component] = min[component].min(value);
                    max[component] = max[component].max(value);
                }
            }
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        let index = list(draft, "accessors")?.len();
        check_cancel(cancel)?;
        push(draft, "accessors", accessor);
        Ok(index)
    }
}
