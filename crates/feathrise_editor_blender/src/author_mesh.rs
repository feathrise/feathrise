//! Blender 只提交可追溯到作者图元的编辑。原 GLB 保留在本次会话内，分片与修改器仍由原生事务写出。
use super::{Child, OpenOptions, Path, PathBuf, Write, bytes_hash, fs, open_glb, GLB_FORMAT_MAX_BYTES};
use bevy::math::{Mat3, Quat, Vec3};
use bevy::prelude::Transform;
use feathrise_editor_animation_model::data::{
    GlbStructure, MeshModifierEdit, MeshModifiers, PrimitivePositionEdit, PrimitivePositionTransform,
};
use serde::Deserialize;
use std::{collections::{BTreeMap, BTreeSet}, io::{BufRead, Read}, sync::atomic::AtomicBool};

#[path = "author_surface.rs"]
mod author_surface;
#[path = "author_weights.rs"]
mod author_weights;
#[path = "author_skeleton.rs"]
mod author_skeleton;

pub(super) const REQUEST: &str = "author.request";
// 工作区内另存的任意 *.glb 都可能属于用户，临时字节不能占用模型文件名。
pub(super) const RESULT: &str = ".author.payload";
const REPLY: &str = "author.reply";
pub(super) const FILES: [&str; 4] = [REQUEST, RESULT, REPLY, ".author.tmp"];

pub(super) struct Exchange {
    path: PathBuf,
    digest: String,
    original: Option<Vec<u8>>,
}

impl Exchange {
    pub(super) fn new(source: &Path, digest: &str) -> Self {
        Self { path: source.to_owned(), digest: digest.to_owned(), original: None }
    }

    // 每次保存至多一个在途请求。只读启动时确定的源，只在独占目录新建候选，脚本不能指定原生写入路径。
    pub(super) fn respond(&mut self, directory: &Path, child: &mut Child) -> Result<(), String> {
        let request = directory.join(REQUEST);
        let result = self.prepare(directory, &request);
        let (signal, message) = match result {
            Ok(hash) => (b'Y', hash),
            Err(reason) => (b'N', reason),
        };
        // 先撤掉请求再通知 Blender，避免同一笔被下一轮轮询重复处理。编辑器退出时 EOF 表示拒绝。
        let mut pipe = child.stdin.take().ok_or("作者网格交接管道已关闭")?;
        fs::remove_file(request).map_err(|e| e.to_string())?;
        // 回执盘满时仍须唤醒正在等待的 Blender，并保留下一次保存使用的管道。
        let signal = if write_new(&directory.join(REPLY), message.as_bytes()).is_ok() { signal } else { b'D' };
        pipe.write_all(&[signal]).map_err(|e| format!("无法回复 Blender 作者网格请求：{e}"))?;
        child.stdin = Some(pipe);
        Ok(()) // 失败信号由 Blender 统一走保存失败提示和错误回执，避免同一笔重复报错。
    }

    pub(super) fn prepare(&mut self, directory: &Path, request: &Path) -> Result<String, String> {
        if self.original.is_none() {
            let mut bytes = Vec::new();
            open_glb(&self.path, GLB_FORMAT_MAX_BYTES)?.take(GLB_FORMAT_MAX_BYTES + 1)
                .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            if bytes_hash(&bytes) != self.digest { return Err(super::changed(&self.path)); }
            self.original = Some(bytes);
        }
        let original = self.original.as_deref().ok_or("缺少冻结的作者网格")?;
        let mut reader = std::io::BufReader::new(fs::File::open(request).map_err(|e| e.to_string())?);
        // 普通网格用框架插件生成完整 GLB，原生网格传 JSON 差量。都在发布前校验真实候选，
        // 不接受脚本指定的外部路径，普通候选无需修复时仅回传本次核过的字节摘要。
        let checking = reader.fill_buf().map_err(|e| e.to_string())?.starts_with(b"glTF");
        let candidate = if checking {
            let mut bytes = Vec::new();
            reader.take(GLB_FORMAT_MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            Some(bytes)
        } else {
            let edits: Option<Request> = serde_json::from_reader(reader)
                .map_err(|e| format!("作者网格交接记录无效：{e}"))?;
            // null 仅冻结启动原件，不生成候选。
            let Some(edits) = edits else { return Ok(self.digest.clone()); };
            apply(original, edits)?
        };
        let bytes = candidate.as_deref().unwrap_or(original);
        let repaired = GlbStructure::publication_repair(original, bytes)?;
        let bytes = repaired.as_deref().unwrap_or(bytes);
        if !checking || repaired.is_some() { write_new(&directory.join(RESULT), bytes)?; }
        Ok(bytes_hash(bytes))
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    OpenOptions::new().create_new(true).write(true).open(path)
        .and_then(|mut out| out.write_all(bytes)).map_err(|e| format!("写入作者网格候选失败：{e}"))
}

// 只传发生变化的点。模型空间按 glTF 的 Y 向上，先核对改前值，再交给原生图元事务。
type Point = (u32, [f32; 3], [f32; 3]);
type Changes = Vec<(usize, Vec<Point>)>;
type Trs = ([f32; 3], [f32; 4], [f32; 3]);
// 显式区分局部移动与替换表面。未知字段表示两端版本不符，不能把未处理的操作当成成功。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    nodes: Vec<NodeEdit>,
    skeleton: Vec<author_skeleton::Row>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeEdit {
    node: usize,
    name: Option<String>,
    trs: Option<Trs>,
    points: Changes,
    surface: Option<author_surface::Surface>,
    weights: Vec<author_weights::RowEdit<i64>>,
}

fn modifiers(doc: &GlbStructure) -> Result<BTreeMap<usize, MeshModifiers>, String> {
    let mut result = BTreeMap::new();
    let nodes = doc.json()["nodes"].as_array().ok_or("缺少作者节点")?;
    for (node, obj) in nodes.iter().enumerate() {
        if obj.get("mesh").is_some() && let Some(settings) = doc.mesh_modifiers(node)? {
            result.insert(node, settings);
        }
    }
    Ok(result)
}

pub(super) fn apply(source: &[u8], edits: Request) -> Result<Option<Vec<u8>>, String> {
    let cancel = AtomicBool::new(false);
    let mut doc = GlbStructure::from_bytes(source)?;
    let settings = modifiers(&doc)?;
    let groups = doc.author_skin_parts(&cancel)?.nodes.into_keys().collect::<BTreeSet<_>>();
    if groups.is_empty() && settings.is_empty()
        && !doc.json()["nodes"].as_array().is_some_and(|nodes| nodes.iter().any(|n| n["skin"].is_u64() && n["mesh"].is_u64())) {
        return Err("没有可验证的修改器或蒙皮来源".into());
    }
    if edits.nodes.is_empty() && edits.skeleton.is_empty() { return Ok(None); }
    // 新骨和它的顶点组可以在一次保存里创建。先在私有候选中分配正式节点号，不按骨名猜测。
    let positions_only = groups.is_empty() && settings.is_empty() && edits.skeleton.is_empty()
        && edits.nodes.iter().all(|n| !n.points.is_empty() && n.surface.is_none() && n.weights.is_empty());
    let mut skeleton = edits.skeleton;
    let added = if skeleton.iter().any(|row| row.0 < 0) {
        author_skeleton::apply(&mut doc, std::mem::take(&mut skeleton), &cancel)?
    } else {
        Default::default()
    };
    let mut touched = BTreeSet::new();
    let mut painted = BTreeSet::new();
    for NodeEdit { node, name, trs, points, surface, weights } in edits.nodes {
        if !touched.insert(node) || doc.node(node)?.mesh.is_none() {
            return Err("作者网格节点重复或已不存在".into());
        }
        if let Some(name) = name { doc.rename_node(node, &name)?; }
        if let Some((pos, rot, size)) = trs {
            doc.set_node_transform(node, Transform {
                translation: Vec3::from_array(pos), rotation: Quat::from_array(rot), scale: Vec3::from_array(size),
            })?;
        }
        if surface.is_some() || !points.is_empty() {
            edit_geometry(&mut doc, node, points, surface.as_ref(), settings.get(&node).copied(),
                groups.contains(&node), &cancel)?;
        }
        // 拆角、插点后使用输出行号。允许同一笔保存中给新增点单独调权或修改分离后的两个角。
        if !weights.is_empty() {
            let rows = weights.into_iter().map(|(part, row, values)| {
                let mapped = values.into_iter().map(|(key, weight)| {
                    let joint = usize::try_from(key).ok().or_else(|| added.get(&key).copied())
                        .ok_or("权重引用了未能确认的新关节")?;
                    Ok((joint, weight))
                }).collect::<Result<_, String>>()?;
                Ok((part, row, mapped))
            }).collect::<Result<Vec<_>, String>>()?;
            author_weights::apply(&mut doc, node, &rows, &cancel)?;
            painted.insert(node);
        }
    }
    // 删除关节前先采用本次明确分配的新权重。仍有关联时由骨架事务拒绝整笔写回。
    author_skeleton::apply(&mut doc, skeleton, &cancel)?;
    // 重新解析真正交回的字节，验证修改器两侧摘要和分片的每条映射、权重、关节与动画引用。
    let bytes = if positions_only { doc.encode_position_update(&cancel)? } else { doc.encode()? };
    let reopened = GlbStructure::from_bytes(&bytes)?;
    let after = reopened.author_skin_parts(&cancel)?.nodes.into_keys().collect::<BTreeSet<_>>();
    if modifiers(&reopened)? != settings || !groups.is_subset(&after) || !after.difference(&groups).all(|i| painted.contains(i)) {
        return Err("回读后修改器或蒙皮分片身份不完整".into());
    }
    Ok(Some(bytes))
}

fn edit_geometry(doc: &mut GlbStructure, node: usize, points: Changes,
    surface: Option<&author_surface::Surface>, options: Option<MeshModifiers>, partitioned: bool,
    cancel: &AtomicBool) -> Result<(), String> {
    if partitioned && surface.is_none() {
        return update_points(doc, node, points, true, cancel);
    }
    if surface.is_some() && !points.is_empty() { return Err("同一网格同时提交了两套位置".into()); }
    let options = options.filter(|o| !o.show_base);
    // edit_surface_transaction 统一归档内置配方，避免 Blender 与原生表面编辑重复写来源。
    let edit = |doc: &mut GlbStructure| -> Result<(), String> {
        *doc = doc.edit_surface_transaction(node, |draft| {
            if let Some(options) = options {
                switch(draft, node, MeshModifiers { show_base: true, ..options }, cancel)?;
            }
            if let Some(data) = surface {
                author_surface::apply(draft, node, data, cancel)?;
            } else {
                update_points(draft, node, points, false, cancel)?;
            }
            if let Some(options) = options { switch(draft, node, options, cancel)?; }
            Ok(true)
        })?.ok_or("基础网格未能更新")?;
        Ok(())
    };
    if let Some(data) = surface.filter(|_| partitioned) {
        author_weights::with_surface(doc, node, data, cancel, edit)?;
    } else {
        edit(doc)?;
    }
    Ok(())
}

fn switch(doc: &mut GlbStructure, node: usize, options: MeshModifiers, cancel: &AtomicBool) -> Result<(), String> {
    let mesh = doc.node(node)?.mesh.ok_or("修改器缺少网格")?;
    let world = doc.node_world_matrix(node)?;
    doc.edit_mesh_modifiers_cancellable(node, mesh, MeshModifierEdit::Set(options), cancel, |next, index, cfg| {
        feathrise_editor_mesh_session::evaluate_mesh_modifiers(
            feathrise_editor_mesh::OPERATIONS.topology, next, node, index, world, cfg, cancel)
    })?;
    Ok(())
}

fn update_points(doc: &mut GlbStructure, node: usize, changes: Changes, partitioned: bool,
    cancel: &AtomicBool) -> Result<(), String> {
    let view = doc.authoring_view(cancel)?;
    let owner = view.node(node)?.ok_or("派生分片不可单独写回")?;
    if partitioned != owner.partitioned { return Err("作者分片身份已变化".into()); }
    let mesh = owner.mesh.ok_or("作者节点没有网格")?;
    let mut inputs = Vec::new();
    for (primitive, points) in changes {
        let (before, indices) = view.primitive_geometry(node, primitive)?;
        let mut after = before.clone();
        let mut affected = BTreeSet::new();
        for (row, expected, value) in points {
            let target = after.get_mut(row as usize).ok_or("作者顶点索引越界")?;
            if target.to_array() != expected || !affected.insert(row) {
                return Err(format!("节点 {node} 图元 {primitive} 的原顶点 {row} 不一致或重复"));
            }
            *target = Vec3::from_array(value);
        }
        inputs.push((primitive, before, indices, after, affected.into_iter().collect::<Vec<_>>()));
    }
    drop(view);
    let edits = inputs.iter().map(|(primitive, before, indices, after, _)| PrimitivePositionEdit {
        primitive: *primitive, expected_positions: before, expected_indices: indices, positions: after,
    }).collect::<Vec<_>>();
    let transforms = inputs.iter().map(|(primitive, _, _, _, ids)| PrimitivePositionTransform {
        primitive: *primitive, local_linear: Mat3::IDENTITY, affected: ids, mirrored: &[], weighted: &[],
    }).collect::<Vec<_>>();
    let updated = if partitioned {
        doc.replace_partitioned_mesh_positions(node, mesh, &edits, &transforms, cancel)?
    } else {
        doc.replace_mesh_positions_transformed_cancellable(node, mesh, &edits, &transforms, cancel)?
    };
    if !updated { return Err("作者顶点改动未写入".into()); }
    Ok(())
}
