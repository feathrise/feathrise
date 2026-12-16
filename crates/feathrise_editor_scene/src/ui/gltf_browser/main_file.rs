//! 主场景沿用文件目录。仅把 SDK 已识别的摆放节点交给场景的摆放行，保留其余原生层级。

use super::{content::{Index, Kind}, mounted::{BuiltinPart, MountedFile}};
use crate::authoring::source_glbs::SourceNodePath;
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

pub(crate) struct MainFile {
    pub(crate) file: Arc<MountedFile>,
    draft_geometry: Arc<MountedFile>,
    draft_node: Arc<MountedFile>,
    native_start: usize,
    by_raw: HashMap<usize, Arc<str>>,
    by_id: HashMap<Arc<str>, Option<usize>>,
    scene_nodes: HashMap<Arc<str>, MainSceneNode>,
    owners: Vec<Option<Arc<str>>>,
}

/// 主场景来源节点的冻结地址；图元下标由当前摆放记录另行核验。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MainSceneNode {
    pub(crate) scene: usize,
    pub(crate) index: usize,
    pub(crate) path: SourceNodePath,
    pub(crate) mesh: Option<u32>,
}

impl MainFile {
    pub(crate) fn new(file: Arc<MountedFile>, nodes: &BTreeMap<usize, String>) -> Arc<Self> {
        Self::new_with_previous(file, nodes, None)
    }

    /// 后台重建时只为逐级核对过原名与父节点的地址续用身份；文件内容版本仍由调用方单独校验。
    pub(crate) fn new_with_previous(file: Arc<MountedFile>, nodes: &BTreeMap<usize, String>,
        previous: Option<&Self>) -> Arc<Self> {
        let previous = previous.filter(|previous| previous.file.path == file.path
            && previous.file.index.default_scene() == file.index.default_scene());
        let same_paths = previous.map(|previous| matching_node_paths(&file.index, &previous.file.index));
        let native_start = (0..file.index.len()).find(|&raw| file.index.get(raw).unwrap().kind != Kind::Animation)
            .unwrap_or(file.index.len());
        let mut by_raw = HashMap::new();
        let mut by_id = HashMap::new();
        let mut owners = vec![None; file.index.len()];
        for raw in file.index.scene_zero() {
            let row = file.index.get(raw).unwrap();
            if matches!(row.kind, Kind::Node | Kind::Joint)
                && let Some(id) = nodes.get(&row.index)
            {
                let id: Arc<str> = Arc::from(id.as_str());
                by_id.entry(id.clone()).and_modify(|slot| *slot = None).or_insert(Some(raw));
                by_raw.insert(raw, id.clone());
                owners[raw] = Some(id);
            } else if let Some(parent) = file.index.parent(raw) {
                owners[raw] = owners[parent].clone();
            }
        }
        // SDK 作者读法允许以非零场景为默认。其已落盘的摆放不能误当成 Scene0 新草稿回填。
        for id in nodes.values() {
            if !by_id.contains_key(id.as_str()) { by_id.insert(Arc::from(id.as_str()), None); }
        }
        let mut scene_nodes = HashMap::new();
        for (id, &raw) in &by_id {
            let Some(raw) = raw else { continue; };
            let row = file.index.get(raw).unwrap();
            let Some(info) = file.index.node_info(row.index) else { continue; };
            let mesh = match info.mesh { Some(mesh) => match u32::try_from(mesh) {
                Ok(mesh) => Some(mesh), Err(_) => continue,
            }, None => None };
            let old_identity = previous.and_then(|previous| previous.scene_node(id))
                .filter(|old| old.scene == file.index.default_scene() && old.index == row.index
                    && same_paths.as_ref().is_some_and(|same| same[raw]))
                .and_then(|old| match &old.path {
                    SourceNodePath::Indexed { identity, .. } => Some(identity.clone()),
                    _ => None,
                });
            let Some(identity) = file.index.node_identity(raw, old_identity) else { continue; };
            scene_nodes.insert(id.clone(), MainSceneNode {
                scene: file.index.default_scene(), index: row.index,
                path: SourceNodePath::Indexed { index: file.index.clone(), raw, identity }, mesh,
            });
        }
        let draft_geometry = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(true)));
        let draft_node = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(false)));
        Arc::new(Self { file, draft_geometry, draft_node, native_start, by_raw, by_id, scene_nodes, owners })
    }

    /// 清理只改动无父级、未挂接的摆放节点，活动场景的节点号和稳定身份沿用原目录。
    pub(crate) fn after_cleanup(&self, file: Arc<MountedFile>) -> Arc<Self> {
        let ids = self.by_raw.iter().map(|(&raw, id)| (self.file.index.get(raw).unwrap().index, id.to_string())).collect();
        Self::new_with_previous(file, &ids, Some(self))
    }

    pub(super) fn draft_builtin(&self, target: &ScenePlacementAssetTarget) -> &Arc<MountedFile> {
        // 灯具和风区保存为无网格节点，创建后先用同结构的叶节点绑定作者记录。
        if crate::authoring::is_builtin_mesh(target) { &self.draft_geometry } else { &self.draft_node }
    }

    pub(super) fn raw_for_placement(&self, id: &str) -> Option<usize> { self.by_id.get(id).copied().flatten() }
    pub(crate) fn scene_node(&self, id: &str) -> Option<&MainSceneNode> { self.scene_nodes.get(id) }
    pub(super) fn placement_hidden(&self, id: &str) -> bool { self.by_id.get(id) == Some(&None) }
    /// 只有代表摆放本身的节点能执行整摆放命令；其网格和图元仍有自己的文件属性。
    pub(super) fn placement_at(&self, raw: usize) -> Option<&str> { self.by_raw.get(&raw).map(AsRef::as_ref) }
    pub(crate) fn path(&self) -> &std::path::Path { &self.file.path }

    pub(crate) fn clip_properties(&self, raw: usize) -> Option<feathrise_editor_animation_model::request::GlbTreeProperties> {
        self.file.index.properties(raw)
    }
    pub(super) fn owner(&self, raw: usize) -> Option<&str> { self.owners.get(raw)?.as_deref() }

    /// 内置网格只有一份直属网格和一个图元。版本交接时必须按当前目录核对每一层。
    pub(super) fn builtin_raw(&self, id: &str, part: BuiltinPart) -> Option<usize> {
        let index = &self.file.index;
        let node = self.raw_for_placement(id)?;
        if part == BuiltinPart::Object { return Some(node); }
        let mesh = node + 1;
        if index.parent(mesh) != Some(node) || !matches!(index.get(mesh)?.kind, Kind::Mesh(1)) { return None; }
        if part == BuiltinPart::Mesh { return Some(mesh); }
        (index.parent(mesh + 1) == Some(mesh) && matches!(index.get(mesh + 1)?.kind, Kind::Primitive { .. })).then_some(mesh + 1)
    }

    pub(super) fn subtree(&self, raw: usize) -> MainRows {
        MainRows { raw, end: self.file.index.subtree_end(raw).unwrap(), base_depth: self.file.index.tree_depth(raw).unwrap() }
    }

    pub(crate) fn animation_names(&self) -> impl Iterator<Item = (usize, &str)> {
        (0..self.native_start).map(|i| (i, self.file.index.get(i).unwrap().name.as_str()))
    }

    /// 摆放行本身由场景负责，其直属 GLB 内容从深度零开始。
    pub(super) fn rows(&self, placement: Option<&str>) -> MainRows {
        match placement {
            None => MainRows { raw: self.native_start, end: self.file.index.len(), base_depth: 0 },
            Some(id) => self.raw_for_placement(id).map_or_else(MainRows::default, |raw| MainRows {
                raw: raw + 1, end: self.file.index.subtree_end(raw).unwrap(),
                base_depth: self.file.index.tree_depth(raw).unwrap() + 1,
            }),
        }
    }
}

/// 新目录按深度优先排列，父路径已经精确核对后才能确认子路径，避免重复遍历深层祖先。
fn matching_node_paths(next: &Index, previous: &Index) -> Vec<bool> {
    let mut same = vec![false; next.len()];
    for raw in next.scene_zero() {
        let Some(row) = next.get(raw).filter(|row| matches!(row.kind, Kind::Node | Kind::Joint)) else { continue; };
        let Some(old_raw) = previous.node_row(row.index) else { continue; };
        let Some(old) = previous.get(old_raw) else { continue; };
        if !matches!(old.kind, Kind::Node | Kind::Joint) || old.name != row.name { continue; }
        same[raw] = match (next.parent(raw), previous.parent(old_raw)) {
            (Some(parent), Some(old_parent)) => match (next.get(parent), previous.get(old_parent)) {
                (Some(a), Some(b)) if matches!(a.kind, Kind::Node | Kind::Joint)
                    && matches!(b.kind, Kind::Node | Kind::Joint) => a.index == b.index && same[parent],
                (Some(a), Some(b)) if a.kind == Kind::Scene && b.kind == Kind::Scene => a.index == b.index,
                _ => false,
            },
            (None, None) => true,
            _ => false,
        };
    }
    same
}

#[derive(Clone, Copy, Default)]
pub(super) struct MainRows { pub(super) raw: usize, end: usize, base_depth: usize }

pub(super) enum MainStep { Row(usize), Skipped, Done }

impl MainRows {
    /// 每次只消费一行或跳过一个已知子树，复用外层每帧的操作预算。
    pub(super) fn step(&mut self, main: &MainFile, compact: bool, collapsed: impl FnOnce(usize) -> bool, relocate: impl FnOnce(&str) -> bool) -> MainStep {
        if self.raw >= self.end { return MainStep::Done; }
        let raw = self.raw;
        let depth = match main.file.index.scene_row(raw, compact) {
            Ok(depth) => depth,
            Err(next) => { self.raw = next; return MainStep::Skipped; }
        };
        // 无组的内嵌摆放仍是文件中原位置的节点；显式移入场景文件夹的摆放才转交场景编排。
        let placement = main.placement_at(raw).is_some_and(relocate);
        self.raw = if placement || collapsed(raw) { main.file.index.subtree_end(raw).unwrap() } else { raw + 1 };
        if placement { MainStep::Skipped }
        else { MainStep::Row(depth - self.base_depth) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::atomic::AtomicBool};

    fn index() -> Index {
        super::super::content::decode(r#"{
            "scene":1,"scenes":[{"nodes":[0]},{"nodes":[1]}],
            "nodes":[{"name":"旧节点","mesh":0},{"name":"","children":[2]}, {"name":"网格","mesh":1}],
            "meshes":[{"primitives":[{}]},{"primitives":[{}]}]
        }"#.as_bytes(), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn main_scene_node_uses_default_scene_and_frozen_source_path() {
        let mut index = index();
        assert!(index.is_scene_zero_row(index.node_row(0).unwrap())); // 外部 GLB 仍选择 Scene0。
        index.use_default_scene().unwrap();
        assert!(index.is_scene_zero_row(index.node_row(2).unwrap()));
        assert!(!index.is_scene_zero_row(index.node_row(0).unwrap()));
        let file = MountedFile::scene(PathBuf::from("scene.glb"), Arc::new(index));
        let main = MainFile::new(file, &[(0, "old".into()), (2, "target".into())].into());
        let node = main.scene_node("target").unwrap();
        assert_eq!((node.scene, node.index, node.mesh), (1, 2, Some(1)));
        assert!(node.path.matches_path(&["GltfNode1".into(), "网格".into()]));
        assert!(!node.path.matches_path(&["GltfNode1".into(), "旧网格".into()]));
        assert!(main.scene_node("old").is_none()); // 不得把非默认场景的同名记录当作活动来源。
    }

    #[test]
    fn main_scene_node_rejects_ambiguous_placement_identity() {
        let mut index = index();
        index.use_default_scene().unwrap();
        let file = MountedFile::scene(PathBuf::from("scene.glb"), Arc::new(index));
        let main = MainFile::new(file, &[(1, "same".into()), (2, "same".into())].into());
        assert!(main.scene_node("same").is_none());
    }

    #[test]
    fn main_scene_node_shares_one_index_for_deep_paths_and_invalidates_old_generation() {
        const DEPTH: usize = 8_192;
        // 每层均含网格：主场景加载也不能预先复制每个祖先路径。
        let nodes = (0..DEPTH).map(|index| {
            if index + 1 < DEPTH { serde_json::json!({"mesh": 0, "children": [index + 1]}) }
            else { serde_json::json!({"mesh": 0}) }
        }).collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&serde_json::json!({"scenes": [{"nodes": [0]}], "nodes": nodes,
            "meshes": [{"name": "mesh", "primitives": [{}]}]})).unwrap();
        let build = || {
            let index = super::super::content::decode(&bytes, &AtomicBool::new(false)).unwrap();
            MountedFile::scene(PathBuf::from("scene.glb"), Arc::new(index))
        };
        let placements = (0..DEPTH).map(|index| (index, format!("id-{index}"))).collect();
        let file = build();
        assert!(file.meshes.is_empty(), "主场景不为每个网格缓存完整路径");
        let main = MainFile::new(file.clone(), &placements);
        let first = main.scene_node("id-0").unwrap();
        let last = main.scene_node(&format!("id-{}", DEPTH - 1)).unwrap();
        for node in [first, last] {
            assert_eq!(node.mesh, Some(0));
            let SourceNodePath::Indexed { index, .. } = &node.path else { panic!("主场景路径必须共享目录"); };
            assert!(Arc::ptr_eq(index, &file.index));
        }
        let mut path = (0..DEPTH).map(|index| format!("GltfNode{index}")).collect::<Vec<_>>();
        assert!(last.path.matches_path(&path));
        path[DEPTH / 2].push('x');
        assert!(!last.path.matches_path(&path)); // 中间祖先变化也必须拒绝迟到事务。
        path[DEPTH / 2].pop();
        path.pop();
        assert!(!last.path.matches_path(&path));
        let reopened = MainFile::new(build(), &placements);
        let rebuilt = reopened.scene_node(&format!("id-{}", DEPTH - 1)).unwrap();
        assert_ne!(last.path, rebuilt.path);
        let source = |node: &MainSceneNode| crate::authoring::source_glbs::SourceGlbTarget {
            path: "scene.glb".into(), world: bevy::math::Mat4::IDENTITY,
            node: Some(crate::authoring::source_glbs::SourceNodeAddress {
                scene: node.scene, index: node.index, mesh: node.mesh, path: node.path.clone(),
            }),
        };
        let original = source(last);
        let mut current = source(rebuilt);
        assert!(!original.same_address(&current), "目录重建必须撤销旧画面票据");
        assert!(original.same_confirmed_address(&current), "源文件再次核对时不能丢弃已确认草稿");
        current.node.as_mut().unwrap().index -= 1;
        assert!(!original.same_confirmed_address(&current), "换到其他节点不能沿用已确认草稿");
        let rebound = MainFile::new_with_previous(build(), &placements, Some(&main));
        assert_eq!(last.path, rebound.scene_node(&format!("id-{}", DEPTH - 1)).unwrap().path);
        let SourceNodePath::Indexed { index, .. } = &rebound.scene_node("id-0").unwrap().path else { unreachable!() };
        assert!(!Arc::ptr_eq(index, &file.index), "重建后路径必须引用新目录，不能长期保留旧目录");
    }

    #[test]
    fn rebind_reuses_only_exact_unchanged_ancestor_paths() {
        let build = |json: serde_json::Value, file: &str| {
            let bytes = serde_json::to_vec(&json).unwrap();
            let index = super::super::content::decode(&bytes, &AtomicBool::new(false)).unwrap();
            MountedFile::scene(PathBuf::from(file), Arc::new(index))
        };
        let source = serde_json::json!({"scenes":[{"nodes":[0, 3]}],
            "nodes":[{"name":"父级", "children":[1]}, {"name":"中间", "children":[2]},
                {"name":"网格", "mesh":0}, {"name":"其他"}],
            "meshes":[{"primitives":[{}]}]});
        let placements = [(2, "target".into())].into();
        let shared = build(source.clone(), "scene.glb");
        let original = MainFile::new(shared.clone(), &placements);
        let path = &original.scene_node("target").unwrap().path;
        let second_view = MainFile::new(shared, &placements);
        assert_eq!(path, &second_view.scene_node("target").unwrap().path, "同一目录中的地址必须相等");

        let mut shifted = source.clone();
        shifted["animations"] = serde_json::json!([{"name":"新增动画"}]);
        let next = MainFile::new_with_previous(build(shifted, "scene.glb"), &placements, Some(&original));
        assert_eq!(path, &next.scene_node("target").unwrap().path, "新增资源行不能改变节点路径");

        let already_mounted = build(source.clone(), "scene.glb");
        let independent = MainFile::new(already_mounted.clone(), &placements);
        let rebound = MainFile::new_with_previous(already_mounted, &placements, Some(&original));
        assert_eq!(independent.scene_node("target").unwrap().path, rebound.scene_node("target").unwrap().path,
            "已挂载目录不能让两个视图使用不同令牌");
        assert_ne!(path, &rebound.scene_node("target").unwrap().path, "令牌已发布时保守保留新目录身份");

        let mut renamed = source.clone();
        renamed["nodes"][0]["name"] = serde_json::json!("新父级");
        let renamed = MainFile::new_with_previous(build(renamed, "scene.glb"), &placements, Some(&original));
        assert_ne!(path, &renamed.scene_node("target").unwrap().path, "祖先原名变化必须撤销令牌");

        let mut moved = source.clone();
        moved["nodes"][0]["children"] = serde_json::json!([]);
        moved["nodes"][3]["children"] = serde_json::json!([1]);
        let moved = MainFile::new_with_previous(build(moved, "scene.glb"), &placements, Some(&original));
        assert_ne!(path, &moved.scene_node("target").unwrap().path, "换父必须撤销令牌");

        let other_file = MainFile::new_with_previous(build(source, "other.glb"), &placements, Some(&original));
        assert_ne!(path, &other_file.scene_node("target").unwrap().path, "不同文件不能继承令牌");
    }
}
