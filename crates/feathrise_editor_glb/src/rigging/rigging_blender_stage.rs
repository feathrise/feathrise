//! 读取 Blender 独占暂存中的精确顶点映射和全宽关节行。输入必须和官方导出图元逐一对应。

use super::super::{
    Elements, Mat4, MeshPart, Range, Value, VertexSkin, active, elements, filled, index, list,
    output_palette, reserved,
};
use crate::files;
use feathrise_editor_glb_model::joint_palette::AuthorOrder;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path, sync::atomic::AtomicBool};

pub(super) const EXTENSION: &str = "FEATHRISE_rigging_stage";
const ROW: usize = 32;

pub(super) struct Binding {
    pub part: MeshPart,
    pub skin: usize,
    pub joint_count: usize,
    pub weights: Vec<VertexSkin>,
    pub order: AuthorOrder,
}

pub(super) fn read(
    document: &Value,
    binary: &[u8],
    directory: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<Binding>, String> {
    if !list(document, "extensionsUsed")?
        .iter()
        .any(|name| name == EXTENSION)
        || list(document, "extensionsRequired")?
            .iter()
            .any(|name| name == EXTENSION)
        || document["extensions"].get(EXTENSION).is_some()
    {
        return Err("Blender 全宽权重暂存扩展缺失或无效".into());
    }
    let nodes = list(document, "nodes")?;
    let meshes = list(document, "meshes")?;
    let skins = list(document, "skins")?;
    let mut used_ordinals = filled(nodes.len(), false, "无法分配 Blender 暂存网格索引", cancel)?;
    let mut bindings = Vec::new();
    for (node, definition) in nodes.iter().enumerate() {
        active(cancel)?;
        let Some(reference) = definition["extensions"].get(EXTENSION) else {
            continue;
        };
        if definition.get("skin").is_some() {
            return Err("全宽权重暂存节点已有标准蒙皮".into());
        }
        let mesh = index(&definition["mesh"])?;
        let skin = index(&reference["skin"])?;
        let ordinal = index(&reference["meshOrdinal"])?;
        let used = used_ordinals
            .get_mut(ordinal)
            .ok_or("Blender 暂存网格序号越界")?;
        if std::mem::replace(used, true) {
            return Err("Blender 暂存网格序号重复".into());
        }
        let vertices = index(&reference["vertexCount"])?;
        let joints = list(skins.get(skin).ok_or("Blender 暂存蒙皮越界")?, "joints")?;
        if vertices == 0 || joints.is_empty() {
            return Err("Blender 暂存没有作者顶点或关节".into());
        }
        let primitives = list(
            meshes.get(mesh).ok_or("Blender 暂存网格越界")?,
            "primitives",
        )?;
        if primitives.is_empty() {
            return Err("Blender 暂存网格没有图元".into());
        }
        let mut counts = reserved(primitives.len(), "无法分配 Blender 暂存图元目录")?;
        for primitive in primitives {
            active(cancel)?;
            let attributes = primitive["attributes"]
                .as_object()
                .ok_or("Blender 暂存缺少图元属性")?;
            if attributes.keys().any(|name| {
                name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_") || is_marker(name)
            }) {
                return Err("Blender 暂存仍有临时顶点标记或窄蒙皮属性".into());
            }
            let position_ref = attributes.get("POSITION").ok_or("Blender 暂存没有位置流")?;
            let position = accessor(document, position_ref, "VEC3", 5126)?;
            counts.push(elements(document, binary, position, 4, 12)?.count);
        }
        let rows_len = vertices
            .checked_mul(ROW)
            .and_then(|n| n.checked_add(16))
            .ok_or("Blender 作者权重长度溢出")?;
        let rows = payload(
            directory,
            ordinal,
            "fwr",
            rows_len,
            &reference["weightSha256"],
            cancel,
        )?;
        let mut cursor = Payload(&rows);
        if rows.len() != rows_len
            || cursor.take(4)? != b"FRW1"
            || cursor.word()? != vertices
            || cursor.word()? != joints.len()
            || cursor.word()? != 4
        {
            return Err("Blender 作者权重目录与官方导出不匹配".into());
        }
        let weight_rows = cursor.0;
        let map_len = counts
            .iter()
            .try_fold(12_usize, |total, &count| {
                count
                    .checked_add(2)
                    .and_then(|n| n.checked_mul(4))
                    .and_then(|n| total.checked_add(n))
            })
            .ok_or("Blender 顶点映射长度溢出")?;
        let mapping = payload(
            directory,
            ordinal,
            "fmap",
            map_len,
            &reference["mappingSha256"],
            cancel,
        )?;
        let (primitives, weights) = project(&mapping, &counts, weight_rows, joints.len(), cancel)?;
        let order = output_palette(&weights, joints.len(), cancel)?;
        let part = MeshPart {
            node,
            mesh,
            primitives,
            world: Mat4::IDENTITY,
        };
        bindings
            .try_reserve(1)
            .map_err(|_| "无法分配 Blender 暂存绑定")?;
        bindings.push(Binding {
            part,
            skin,
            joint_count: joints.len(),
            weights,
            order,
        });
    }
    if bindings.is_empty() || used_ordinals.iter().take(bindings.len()).any(|&used| !used) {
        return Err("Blender 全宽蒙皮交接缺少连续的暂存节点".into());
    }
    Ok(bindings)
}

fn is_marker(name: &str) -> bool {
    let Some(key) = name.strip_prefix("_FEATHRISE_") else {
        return false;
    };
    let Some(token) = key.strip_suffix("_LO").or_else(|| key.strip_suffix("_HI")) else {
        return false;
    };
    token.len() == 32 && token.as_bytes().iter().all(u8::is_ascii_hexdigit)
}

pub(super) fn remove_extensions(document: &mut Value, bindings: &[Binding]) {
    if let Some(names) = document["extensionsUsed"].as_array_mut() {
        names.retain(|name| name != EXTENSION);
        if names.is_empty() {
            document
                .as_object_mut()
                .expect("导出文档已核验")
                .remove("extensionsUsed");
        }
    }
    for binding in bindings {
        let node = document["nodes"][binding.part.node]
            .as_object_mut()
            .expect("节点已核验");
        let extensions = node
            .get_mut("extensions")
            .and_then(Value::as_object_mut)
            .expect("暂存扩展已核验");
        extensions.remove(EXTENSION);
        if extensions.is_empty() {
            node.remove("extensions");
        }
    }
}

pub(super) fn accessor<'a>(
    doc: &'a Value,
    reference: &Value,
    shape: &str,
    component: usize,
) -> Result<&'a Value, String> {
    let value = list(doc, "accessors")?
        .get(index(reference)?)
        .ok_or("绑骨访问器越界")?;
    if value["type"] != shape || index(&value["componentType"])? != component {
        return Err("绑骨访问器类型或分量无效".into());
    }
    Ok(value)
}

fn payload(
    directory: &Path,
    ordinal: usize,
    suffix: &str,
    maximum: usize,
    expected: &Value,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    active(cancel)?;
    let path = directory.join(format!("mesh-{ordinal}.{suffix}"));
    let metadata =
        files::ordinary(&path).map_err(|error| format!("Blender 权重旁文件不可用：{error}"))?;
    let len = usize::try_from(metadata.len()).map_err(|_| "Blender 权重旁文件长度溢出")?;
    if !metadata.is_file() || len > maximum {
        return Err("Blender 权重旁文件超出所声明的图元或顶点范围".into());
    }
    let mut bytes = reserved(len, "无法分配 Blender 权重旁文件")?;
    let mut file = File::open(&path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut block = [0_u8; 64 * 1024];
    while bytes.len() < len {
        active(cancel)?;
        let size = (len - bytes.len()).min(block.len());
        let chunk = &mut block[..size];
        file.read_exact(chunk)
            .map_err(|error| format!("读取 Blender 权重旁文件失败：{error}"))?;
        digest.update(&*chunk);
        bytes.extend_from_slice(chunk);
    }
    if file.metadata().map_err(|error| error.to_string())?.len() != metadata.len()
        || expected.as_str() != Some(hex(digest.finalize().into()).as_str())
    {
        return Err("Blender 权重旁文件长度或 SHA-256 不匹配".into());
    }
    Ok(bytes)
}

pub(super) fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for byte in bytes {
        write!(&mut output, "{byte:02x}").expect("写入字符串不会失败");
    }
    output
}

struct Payload<'a>(&'a [u8]);

impl<'a> Payload<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let (head, tail) = self
            .0
            .split_at_checked(count)
            .ok_or("Blender 权重旁文件被截断")?;
        self.0 = tail;
        Ok(head)
    }

    fn word(&mut self) -> Result<usize, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("已读四字节")) as usize)
    }
}

fn weight(bytes: &[u8]) -> VertexSkin {
    let read = |offset| {
        bytes[offset..offset + 4]
            .try_into()
            .expect("已核对四影响行长度")
    };
    VertexSkin {
        joints: std::array::from_fn(|i| u32::from_le_bytes(read(i * 4)) as usize),
        weights: std::array::from_fn(|i| f32::from_le_bytes(read(16 + i * 4))),
    }
}

fn verify_weight(row: &VertexSkin, joints: usize) -> Result<(), String> {
    for (lane, (&slot, &weight)) in row.joints.iter().zip(&row.weights).enumerate() {
        if slot >= joints
            || !weight.is_finite()
            || weight < 0.0
            || weight > 0.0 && (0..lane).any(|i| row.joints[i] == slot && row.weights[i] > 0.0)
        {
            return Err("Blender 作者行有无效或重复的关节影响".into());
        }
    }
    let sum = row.weights.iter().sum::<f32>();
    if sum == 0.0 {
        return Err("Blender 导出顶点需要参考骨架之外的中性关节".into());
    }
    if (sum - 1.0).abs() > 1e-4 {
        return Err("Blender 作者权重没有归一化".into());
    }
    Ok(())
}

fn project(
    mapping: &[u8],
    counts: &[usize],
    rows: &[u8],
    joints: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<Range<usize>>, Vec<VertexSkin>), String> {
    let mut map = Payload(mapping);
    if map.take(4)? != b"FMP1" || map.word()? != counts.len() {
        return Err("Blender 顶点映射头与导出图元数量不匹配".into());
    }
    let variants = map.word()?;
    if variants == 0 || variants > counts.len() {
        return Err("Blender 顶点映射目录无效".into());
    }
    let mut expected = filled(variants, 0, "无法分配 Blender 共享顶点映射", cancel)?;
    let mut ordinals = reserved(counts.len(), "无法分配 Blender 图元映射")?;
    for &count in counts {
        active(cancel)?;
        let index = map.word()?;
        let old = expected.get_mut(index).ok_or("Blender 顶点映射序号越界")?;
        if *old != 0 && *old != count {
            return Err("Blender 共享图元映射的顶点数不一致".into());
        }
        *old = count;
        ordinals.push(index);
    }
    let mut ranges = reserved(variants, "无法分配 Blender 顶点范围")?;
    let mut projected = Vec::new();
    for count in expected {
        active(cancel)?;
        if count == 0 || map.word()? != count {
            return Err("Blender 顶点映射与图元位置流不对应".into());
        }
        let start = projected.len();
        projected
            .try_reserve(count)
            .map_err(|_| "无法分配 Blender 映射后的权重")?;
        for vertex in 0..count {
            if vertex % 4096 == 0 {
                active(cancel)?;
            }
            let author = map.word()?;
            if author >= rows.len() / ROW {
                return Err("Blender 顶点映射引用不存在的作者顶点".into());
            }
            // 对官方位置流中实际保留的作者顶点核验蒙皮，未导出的空行不参与关节重排。
            let row = weight(&rows[author * ROW..(author + 1) * ROW]);
            verify_weight(&row, joints)?;
            projected.push(row);
        }
        ranges.push(start..projected.len());
    }
    if !map.0.is_empty() {
        return Err("Blender 顶点映射有多余数据".into());
    }
    let mut result = reserved(ordinals.len(), "无法分配 Blender 映射结果目录")?;
    for ordinal in ordinals {
        active(cancel)?;
        result.push(ranges[ordinal].clone());
    }
    Ok((result, projected))
}

pub(super) fn matrices<'a>(
    doc: &Value,
    binary: &'a [u8],
    skin: &Value,
) -> Result<Elements<'a>, String> {
    let definition = accessor(doc, &skin["inverseBindMatrices"], "MAT4", 5126)?;
    let values = elements(doc, binary, definition, 4, 64)?;
    if values.count != list(skin, "joints")?.len() {
        return Err("Blender 官方逆绑定数量与关节表不一致".into());
    }
    Ok(values)
}

pub(super) fn matrix(bytes: &[u8]) -> Mat4 {
    Mat4::from_cols_array(&std::array::from_fn(|i| {
        f32::from_le_bytes(
            bytes[i * 4..i * 4 + 4]
                .try_into()
                .expect("逆绑定矩阵已验证宽度"),
        )
    }))
}
