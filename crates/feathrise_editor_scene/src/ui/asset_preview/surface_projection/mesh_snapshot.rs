//! 按字节预算冻结可见网格，供后台生成蒙皮绘制分组。

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, MeshAccessError, MeshAttributeCompressionFlags, MeshVertexAttribute,
        MeshVertexBufferLayouts, PrimitiveTopology, VertexAttributeValues, morph::MorphAttributes,
        octahedral_decode_signed, octahedral_decode_tangent, skinning::{JointAabb, JointIndex, SkinnedMeshBounds}},
    prelude::{Mesh, Vec2, Vec3},
    shape::{Aabb2d, Aabb3d},
};
use std::collections::LinkedList;

// 单次分配受帧预算和块尺寸共同约束；这不是模型的总大小限制。
const BLOCK_BYTES: usize = 64 * 1024;

struct Blocks<T> {
    blocks: LinkedList<Vec<T>>,
    len: usize,
}

impl<T: Clone> Blocks<T> {
    fn new() -> Self { Self { blocks: LinkedList::new(), len: 0 } }

    fn push(&mut self, values: &[T]) -> Result<(), String> {
        let mut block = Vec::new();
        block.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
        block.extend_from_slice(values);
        self.len += block.len();
        self.blocks.push_back(block);
        Ok(())
    }

    /// 只在后台调用，避免主线程 Vec 扩容时搬运整份已复制数据。
    fn flatten(self) -> Result<Vec<T>, String> {
        let mut values = Vec::new();
        values.try_reserve_exact(self.len).map_err(|error| error.to_string())?;
        for block in self.blocks { values.extend(block); }
        Ok(values)
    }
}

// Bevy 的属性值没有公开的分片复制接口；这里保留其完整格式，避免丢掉自定义属性。
macro_rules! attributes {
    ($($variant:ident),+ $(,)?) => {
        fn empty(source: &VertexAttributeValues) -> VertexAttributeValues {
            match source {
                $(VertexAttributeValues::$variant(_) => VertexAttributeValues::$variant(Vec::new()),)+
            }
        }

        fn append(source: &VertexAttributeValues, target: &mut VertexAttributeValues,
            range: std::ops::Range<usize>) -> Result<(), String>
        {
            match (source, target) {
                $((VertexAttributeValues::$variant(source), VertexAttributeValues::$variant(target)) => {
                    let values = source.get(range).ok_or("源顶点属性长度已变化")?;
                    target.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
                    target.extend_from_slice(values);
                    Ok(())
                },)+
                _ => Err("源顶点属性格式已变化".into()),
            }
        }

        fn flatten(empty: VertexAttributeValues, blocks: LinkedList<VertexAttributeValues>,
            length: usize) -> Result<VertexAttributeValues, String>
        {
            match empty {
                $(VertexAttributeValues::$variant(mut result) => {
                    result.try_reserve_exact(length).map_err(|error| error.to_string())?;
                    for block in blocks {
                        let VertexAttributeValues::$variant(values) = block else {
                            return Err("顶点属性分块格式不一致".into());
                        };
                        result.extend(values);
                    }
                    Ok(VertexAttributeValues::$variant(result))
                },)+
            }
        }

        /// 同一顶点映射用于内建和自定义属性；只在后台访问完整数组。
        pub(super) fn gather(source: &VertexAttributeValues, vertices: &[u32],
            cancel: &std::sync::atomic::AtomicBool) -> Result<VertexAttributeValues, String> {
            match source {
                $(VertexAttributeValues::$variant(values) => {
                    let mut output = Vec::new();
                    output.try_reserve_exact(vertices.len()).map_err(|error| error.to_string())?;
                    for (position, &index) in vertices.iter().enumerate() {
                        if position % 4096 == 0 && cancel.load(std::sync::atomic::Ordering::Acquire) {
                            return Err("关节绘制分组已取消".into());
                        }
                        output.push(*values.get(index as usize).ok_or("绘制分组引用了不存在的源顶点")?);
                    }
                    Ok(VertexAttributeValues::$variant(output))
                },)+
            }
        }
    };
}

attributes!(
    Uint8, Uint8x2, Uint8x4, Sint8, Sint8x2, Sint8x4, Unorm8, Unorm8x2, Unorm8x4,
    Snorm8, Snorm8x2, Snorm8x4, Uint16, Uint16x2, Uint16x4, Sint16, Sint16x2, Sint16x4,
    Unorm16, Unorm16x2, Unorm16x4, Snorm16, Snorm16x2, Snorm16x4, Float16, Float16x2,
    Float16x4, Float32, Float32x2, Float32x3, Float32x4, Uint32, Uint32x2, Uint32x3,
    Uint32x4, Sint32, Sint32x2, Sint32x3, Sint32x4, Float64, Float64x2, Float64x3,
    Float64x4, Unorm10_10_10_2, Unorm8x4Bgra,
);

struct Attribute {
    descriptor: MeshVertexAttribute,
    length: usize,
    empty: VertexAttributeValues,
    blocks: LinkedList<VertexAttributeValues>,
    copied: usize,
}

enum IndexBlocks { U16(Blocks<u16>), U32(Blocks<u32>) }

/// 与 Bevy 着色器使用相同的解码；只处理后台拥有的快照，不改原资产。
fn uncompressed(
    attribute: MeshVertexAttribute,
    values: VertexAttributeValues,
    flags: MeshAttributeCompressionFlags,
    aabb: Option<Aabb3d>,
    uv_ranges: [Option<Aabb2d>; 2],
) -> Result<(MeshVertexAttribute, VertexAttributeValues, MeshAttributeCompressionFlags), String> {
    use MeshAttributeCompressionFlags as C;
    let snorm = |value: i16| (value as f32 / i16::MAX as f32).max(-1.0);
    let snorm2 = |value: [i16; 2]| Vec2::new(snorm(value[0]), snorm(value[1]));
    if attribute.id == Mesh::ATTRIBUTE_POSITION.id && flags.contains(C::COMPRESS_POSITION) {
        let VertexAttributeValues::Snorm16x4(values) = values else { return Err("压缩位置格式不匹配".into()) };
        let bounds = aabb.ok_or("压缩位置缺少原始包围范围")?;
        let min: Vec3 = bounds.min.into();
        let max: Vec3 = bounds.max.into();
        let center = (min + max) * 0.5;
        let half = (max - min) * 0.5;
        let mut output = Vec::new();
        output.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
        output.extend(values.into_iter().map(|value| {
            (center + half * Vec3::new(snorm(value[0]), snorm(value[1]), snorm(value[2]))).to_array()
        }));
        return Ok((Mesh::ATTRIBUTE_POSITION, VertexAttributeValues::Float32x3(output), C::COMPRESS_POSITION));
    }
    if attribute.id == Mesh::ATTRIBUTE_NORMAL.id && flags.contains(C::COMPRESS_NORMAL) {
        let VertexAttributeValues::Snorm16x2(values) = values else { return Err("压缩法线格式不匹配".into()) };
        let mut output = Vec::new();
        output.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
        output.extend(values.into_iter().map(|value| octahedral_decode_signed(snorm2(value)).to_array()));
        return Ok((Mesh::ATTRIBUTE_NORMAL, VertexAttributeValues::Float32x3(output), C::COMPRESS_NORMAL));
    }
    if attribute.id == Mesh::ATTRIBUTE_TANGENT.id && flags.contains(C::COMPRESS_TANGENT) {
        let VertexAttributeValues::Snorm16x2(values) = values else { return Err("压缩切线格式不匹配".into()) };
        let mut output = Vec::new();
        output.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
        output.extend(values.into_iter().map(|value| {
            let (tangent, sign) = octahedral_decode_tangent(snorm2(value));
            tangent.extend(sign).to_array()
        }));
        return Ok((Mesh::ATTRIBUTE_TANGENT, VertexAttributeValues::Float32x4(output), C::COMPRESS_TANGENT));
    }
    for (index, descriptor, flag) in [
        (0, Mesh::ATTRIBUTE_UV_0, C::COMPRESS_UV0), (1, Mesh::ATTRIBUTE_UV_1, C::COMPRESS_UV1),
    ] {
        if attribute.id != descriptor.id || !flags.contains(flag) { continue; }
        let VertexAttributeValues::Unorm16x2(values) = values else { return Err("压缩 UV 格式不匹配".into()) };
        let bounds = uv_ranges[index].ok_or("压缩 UV 缺少原始范围")?;
        let mut output = Vec::new();
        output.try_reserve_exact(values.len()).map_err(|error| error.to_string())?;
        output.extend(values.into_iter().map(|value| {
            (bounds.min + (bounds.max - bounds.min)
                * Vec2::new(value[0] as f32 / u16::MAX as f32, value[1] as f32 / u16::MAX as f32)).to_array()
        }));
        return Ok((descriptor, VertexAttributeValues::Float32x2(output), flag));
    }
    Ok((attribute, values, C::empty()))
}

struct Bounds {
    aabbs: Blocks<JointAabb>,
    joints: Blocks<JointIndex>,
    aabb_length: usize,
    joint_length: usize,
}

impl Bounds {
    fn new(source: &SkinnedMeshBounds) -> Self {
        Self { aabbs: Blocks::new(), joints: Blocks::new(),
            aabb_length: source.aabbs.len(), joint_length: source.aabb_index_to_joint_index.len() }
    }

    fn advance(&mut self, source: &SkinnedMeshBounds, bytes: &mut usize) -> Result<bool, String> {
        if source.aabbs.len() != self.aabb_length || source.aabb_index_to_joint_index.len() != self.joint_length {
            return Err("源蒙皮包围范围已变化".into());
        }
        let stride = std::mem::size_of::<JointAabb>();
        while self.aabbs.len < self.aabb_length {
            let count = (*bytes / stride).min(BLOCK_BYTES / stride).min(self.aabb_length - self.aabbs.len);
            if count == 0 { return Ok(false); }
            self.aabbs.push(&source.aabbs[self.aabbs.len..self.aabbs.len + count])?;
            *bytes -= count * stride;
        }
        let stride = std::mem::size_of::<JointIndex>();
        while self.joints.len < self.joint_length {
            let count = (*bytes / stride).min(BLOCK_BYTES / stride).min(self.joint_length - self.joints.len);
            if count == 0 { return Ok(false); }
            self.joints.push(&source.aabb_index_to_joint_index[self.joints.len..self.joints.len + count])?;
            *bytes -= count * stride;
        }
        Ok(true)
    }

    fn complete(&self) -> bool {
        self.aabbs.len == self.aabb_length && self.joints.len == self.joint_length
    }

    fn flatten(self) -> Result<SkinnedMeshBounds, String> {
        if !self.complete() { return Err("蒙皮包围范围快照尚未完成".into()); }
        Ok(SkinnedMeshBounds { aabbs: self.aabbs.flatten()?, aabb_index_to_joint_index: self.joints.flatten()? })
    }
}

/// 名称也可能很长；按 UTF-8 字节分块，最后在后台恢复字符串。
struct Names {
    count: usize,
    index: usize,
    offset: usize,
    current_length: Option<usize>,
    current: Blocks<u8>,
    completed: LinkedList<Blocks<u8>>,
}

impl Names {
    fn new(count: usize) -> Self {
        Self { count, index: 0, offset: 0, current_length: None,
            current: Blocks::new(), completed: LinkedList::new() }
    }

    fn advance(&mut self, names: &[String], bytes: &mut usize) -> Result<bool, String> {
        if names.len() != self.count { return Err("形态目标名称数量已变化".into()); }
        while let Some(name) = names.get(self.index) {
            if self.current_length.is_none() {
                // 空字符串也消耗调度预算，避免数量极多时整帧遍历。
                if *bytes == 0 { return Ok(false); }
                *bytes -= 1;
                self.current_length = Some(name.len());
            }
            if self.current_length != Some(name.len()) { return Err("形态目标名称已变化".into()); }
            let count = (*bytes).min(BLOCK_BYTES).min(name.len() - self.offset);
            if count > 0 {
                self.current.push(&name.as_bytes()[self.offset..self.offset + count])?;
                self.offset += count;
                *bytes -= count;
            }
            if self.offset != name.len() { return Ok(false); }
            self.completed.push_back(std::mem::replace(&mut self.current, Blocks::new()));
            self.index += 1;
            self.offset = 0;
            self.current_length = None;
        }
        Ok(true)
    }

    fn flatten(self) -> Result<Vec<String>, String> {
        if self.index != self.count { return Err("形态目标名称快照尚未完成".into()); }
        let mut names = Vec::new();
        names.try_reserve_exact(self.count).map_err(|error| error.to_string())?;
        for blocks in self.completed {
            names.push(String::from_utf8(blocks.flatten()?).map_err(|error| error.to_string())?);
        }
        Ok(names)
    }
}

/// 外层持有 Mesh 句柄和资产事件代次；代次改变必须放弃整份快照。
pub(super) struct MeshSnapshot {
    topology: PrimitiveTopology,
    usage: RenderAssetUsages,
    raytracing: bool,
    attributes: Vec<Attribute>,
    attribute: usize,
    indices: Option<IndexBlocks>,
    index_length: usize,
    morph: Option<Blocks<MorphAttributes>>,
    morph_length: usize,
    names: Option<Names>,
    final_aabb: Option<Aabb3d>,
    final_uv_ranges: [Option<Aabb2d>; 2],
    compression: MeshAttributeCompressionFlags,
    bounds: Option<Bounds>,
}

impl MeshSnapshot {
    pub(super) fn new(mesh: &Mesh) -> Result<Self, String> {
        let attributes = mesh.try_attributes().map_err(|error| error.to_string())?
            .map(|(descriptor, values)| Attribute {
                descriptor: *descriptor, length: values.len(), empty: empty(values),
                blocks: LinkedList::new(), copied: 0,
            }).collect();
        // 原标志只读，后续在后台按原 AABB/UV 范围解码，不能静默当成普通属性。
        let mut layouts = MeshVertexBufferLayouts::default();
        let compression = mesh.get_mesh_vertex_buffer_layout(&mut layouts).0.get_attribute_compression();
        let indices = mesh.try_indices_option().map_err(|error| error.to_string())?;
        let (indices, index_length) = match indices {
            Some(Indices::U16(values)) => (Some(IndexBlocks::U16(Blocks::new())), values.len()),
            Some(Indices::U32(values)) => (Some(IndexBlocks::U32(Blocks::new())), values.len()),
            None => (None, 0),
        };
        let morph = match mesh.try_morph_targets() {
            Ok(values) => Some(values),
            Err(MeshAccessError::NotFound) => None,
            Err(error) => return Err(error.to_string()),
        };
        let morph_length = morph.map_or(0, Vec::len);
        let names = mesh.try_morph_target_names().map_err(|error| error.to_string())?
            .map(|names| Names::new(names.len()));
        Ok(Self { topology: mesh.primitive_topology(), usage: mesh.asset_usage,
            raytracing: mesh.enable_raytracing, attributes, attribute: 0, indices, index_length,
            morph: morph.map(|_| Blocks::new()), morph_length, names,
            final_aabb: mesh.final_aabb, final_uv_ranges: mesh.final_uv_ranges, compression,
            bounds: mesh.skinned_mesh_bounds().map(Bounds::new) })
    }

    /// 调用者每次都先核对同一资产代次，不能将相同句柄误当成相同内容。
    pub(super) fn advance(&mut self, mesh: &Mesh, mut bytes: usize) -> Result<bool, String> {
        if mesh.primitive_topology() != self.topology { return Err("源网格拓扑已变化".into()); }
        while let Some(attribute) = self.attributes.get_mut(self.attribute) {
            let source = mesh.try_attribute(attribute.descriptor.id).map_err(|error| error.to_string())?;
            if source.len() != attribute.length { return Err("源顶点属性长度已变化".into()); }
            let start = attribute.copied;
            if start == attribute.length { self.attribute += 1; continue; }
            let stride = attribute.descriptor.format.size() as usize;
            let count = (bytes / stride).min((BLOCK_BYTES / stride).max(1)).min(attribute.length - start);
            if count == 0 { return Ok(false); }
            let mut block = empty(source);
            append(source, &mut block, start..start + count)?;
            attribute.blocks.push_back(block);
            attribute.copied += count;
            bytes -= count * stride;
        }
        let source_indices = mesh.try_indices_option().map_err(|error| error.to_string())?;
        match (source_indices, self.indices.as_mut()) {
            (Some(Indices::U16(source)), Some(IndexBlocks::U16(target))) if source.len() == self.index_length => {
                while target.len < source.len() {
                    let count = (bytes / 2).min(BLOCK_BYTES / 2).min(source.len() - target.len);
                    if count == 0 { return Ok(false); }
                    target.push(&source[target.len..target.len + count])?;
                    bytes -= count * 2;
                }
            }
            (Some(Indices::U32(source)), Some(IndexBlocks::U32(target))) if source.len() == self.index_length => {
                while target.len < source.len() {
                    let count = (bytes / 4).min(BLOCK_BYTES / 4).min(source.len() - target.len);
                    if count == 0 { return Ok(false); }
                    target.push(&source[target.len..target.len + count])?;
                    bytes -= count * 4;
                }
            }
            (None, None) => {}
            _ => return Err("源网格索引已变化".into()),
        }
        let source_morph = match mesh.try_morph_targets() {
            Ok(values) => Some(values),
            Err(MeshAccessError::NotFound) => None,
            Err(error) => return Err(error.to_string()),
        };
        match (source_morph, self.morph.as_mut()) {
            (Some(source), Some(target)) if source.len() == self.morph_length => {
                let stride = std::mem::size_of::<MorphAttributes>();
                while target.len < source.len() {
                    let count = (bytes / stride).min((BLOCK_BYTES / stride).max(1)).min(source.len() - target.len);
                    if count == 0 { return Ok(false); }
                    target.push(&source[target.len..target.len + count])?;
                    bytes -= count * stride;
                }
            }
            (None, None) => {}
            _ => return Err("源形态目标已变化".into()),
        }
        match (mesh.try_morph_target_names().map_err(|error| error.to_string())?, self.names.as_mut()) {
            (Some(source), Some(target)) => {
                if !target.advance(source, &mut bytes)? { return Ok(false); }
            }
            (None, None) => {}
            _ => return Err("源形态目标名称已变化".into()),
        }
        match (mesh.skinned_mesh_bounds(), self.bounds.as_mut()) {
            (Some(source), Some(target)) => target.advance(source, &mut bytes),
            (None, None) => Ok(true),
            _ => Err("源蒙皮包围范围已变化".into()),
        }
    }

    /// 完整结果按所有权交给后台；不得在主线程继续复制顶点。
    pub(super) fn into_mesh(self) -> Result<Mesh, String> {
        let indices_complete = match &self.indices {
            Some(IndexBlocks::U16(values)) => values.len == self.index_length,
            Some(IndexBlocks::U32(values)) => values.len == self.index_length,
            None => self.index_length == 0,
        };
        if self.attribute != self.attributes.len()
            || !indices_complete
            || self.morph.as_ref().map_or(0, |values| values.len) != self.morph_length
            || self.names.as_ref().is_some_and(|names| names.index != names.count)
            || self.bounds.as_ref().is_some_and(|bounds| !bounds.complete())
        { return Err("源网格快照尚未完成".into()); }
        let mut mesh = Mesh::new(self.topology, self.usage);
        mesh.enable_raytracing = self.raytracing;
        mesh.final_aabb = self.final_aabb;
        mesh.final_uv_ranges = self.final_uv_ranges;
        let mut decoded = MeshAttributeCompressionFlags::empty();
        for attribute in self.attributes {
            let values = flatten(attribute.empty, attribute.blocks, attribute.length)?;
            let (descriptor, values, flag) = uncompressed(attribute.descriptor, values, self.compression,
                self.final_aabb, self.final_uv_ranges)?;
            decoded |= flag;
            mesh.insert_attribute(descriptor, values);
        }
        if decoded != self.compression { return Err("源压缩标志缺少对应顶点属性".into()); }
        if let Some(indices) = self.indices {
            mesh.insert_indices(match indices {
                IndexBlocks::U16(values) => Indices::U16(values.flatten()?),
                IndexBlocks::U32(values) => Indices::U32(values.flatten()?),
            });
        }
        if let Some(morph) = self.morph { mesh.set_morph_targets(morph.flatten()?); }
        if let Some(names) = self.names { mesh.set_morph_target_names(names.flatten()?); }
        // 原快照保留源局部关节下标；绘制组必须另按局部调色板重映射或重算，不能直接照搬。
        if let Some(bounds) = self.bounds { mesh.set_skinned_mesh_bounds(Some(bounds.flatten()?)); }
        Ok(mesh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::{Vec2, Vec3};

    #[test]
    fn copies_attributes_indices_morph_names_and_bounds_over_multiple_frames() {
        let mut source = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        source.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
        source.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[299_u16, 0, 0, 0]; 3]));
        source.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; 3]);
        source.insert_indices(Indices::U32(vec![0, 1, 2]));
        source.set_morph_targets(vec![MorphAttributes {
            position: Vec3::new(0.0, 1.0, 0.0), ..Default::default()
        }; 6]);
        source.set_morph_target_names(vec!["细节变化".into(), "".into()]);
        source.final_aabb = Some(Aabb3d { min: (-Vec3::ONE).into(), max: Vec3::ONE.into() });
        source.final_uv_ranges = [Some(Aabb2d { min: Vec2::ZERO, max: Vec2::ONE }), None];
        source.set_skinned_mesh_bounds(Some(SkinnedMeshBounds {
            aabbs: vec![JointAabb { center: Vec3::ONE, half_size: Vec3::splat(2.) }],
            aabb_index_to_joint_index: vec![JointIndex(299)],
        }));

        let mut snapshot = MeshSnapshot::new(&source).unwrap();
        let mut frames = 0;
        while !snapshot.advance(&source, 64).unwrap() {
            frames += 1;
            assert!(frames < 100);
        }
        assert!(frames > 1);
        let result = snapshot.into_mesh().unwrap();
        for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_JOINT_INDEX, Mesh::ATTRIBUTE_JOINT_WEIGHT] {
            assert_eq!(result.attribute(attribute), source.attribute(attribute));
        }
        assert_eq!(result.indices(), source.indices());
        assert_eq!(result.try_morph_targets().unwrap(), source.try_morph_targets().unwrap());
        assert_eq!(result.morph_target_names(), source.morph_target_names());
        assert_eq!(result.skinned_mesh_bounds(), source.skinned_mesh_bounds());
        assert_eq!(result.final_aabb, source.final_aabb);
        assert_eq!(result.final_uv_ranges, source.final_uv_ranges);
    }

    #[test]
    fn incomplete_snapshot_cannot_be_published() {
        let mut source = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        source.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.]; 32]);
        let mut snapshot = MeshSnapshot::new(&source).unwrap();
        assert!(!snapshot.advance(&source, 12).unwrap());
        assert!(snapshot.into_mesh().is_err());
    }

    #[test]
    fn compressed_attributes_decode_like_the_bevy_shader() {
        let positions = vec![[-2., 1., 0.], [3., 1., 2.], [0., -4., 1.]];
        let normals = vec![[0., 0., 1.]; 3];
        let tangents = vec![[1., 0., 0., 1.]; 3];
        let uv = vec![[-2., 1.], [3., 4.], [0., 2.]];
        let mut source = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        source.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
        source.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.clone());
        source.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents.clone());
        source.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv.clone());
        source.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv.clone());
        source.compress_positions().unwrap().compress_normals().unwrap().compress_tangents().unwrap()
            .compress_uv0().unwrap().compress_uv1().unwrap();
        let mut snapshot = MeshSnapshot::new(&source).unwrap();
        while !snapshot.advance(&source, 64).unwrap() {}
        let result = snapshot.into_mesh().unwrap();
        let mut layouts = MeshVertexBufferLayouts::default();
        assert!(result.get_mesh_vertex_buffer_layout(&mut layouts).0.get_attribute_compression().is_empty());
        let VertexAttributeValues::Float32x3(actual) = result.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() else { panic!() };
        for (actual, expected) in actual.iter().zip(positions) {
            assert!(Vec3::from_array(*actual).distance(Vec3::from_array(expected)) < 0.001);
        }
        let VertexAttributeValues::Float32x3(actual) = result.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap() else { panic!() };
        for (actual, expected) in actual.iter().zip(normals) {
            assert!(Vec3::from_array(*actual).distance(Vec3::from_array(expected)) < 0.001);
        }
        let VertexAttributeValues::Float32x4(actual) = result.attribute(Mesh::ATTRIBUTE_TANGENT).unwrap() else { panic!() };
        for (actual, expected) in actual.iter().zip(tangents) {
            assert!(bevy::prelude::Vec4::from_array(*actual).distance(bevy::prelude::Vec4::from_array(expected)) < 0.001);
        }
        for descriptor in [Mesh::ATTRIBUTE_UV_0, Mesh::ATTRIBUTE_UV_1] {
            let VertexAttributeValues::Float32x2(actual) = result.attribute(descriptor).unwrap() else { panic!() };
            for (actual, expected) in actual.iter().zip(&uv) {
                assert!(Vec2::from_array(*actual).distance(Vec2::from_array(*expected)) < 0.001);
            }
        }
    }
}
