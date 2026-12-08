//! 主场景沿用文件目录。仅把 SDK 已识别的摆放节点交给场景的摆放行，保留其余原生层级。

use super::{content::{Index, Kind}, mounted::{BuiltinPart, MountedFile}};
use crate::authoring::source_glbs::SourceNodePath;
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

pub(crate) struct MainFile {
    pub(super) file: Arc<MountedFile>,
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
            scene_nodes.insert(id.clone(), MainSceneNode {
                scene: file.index.default_scene(), index: row.index,
                path: SourceNodePath::Indexed { index: file.index.clone(), raw }, mesh,
            });
        }
        let draft_geometry = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(true)));
        let draft_node = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(false)));
        Arc::new(Self { file, draft_geometry, draft_node, native_start, by_raw, by_id, scene_nodes, owners })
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

#[derive(Clone, Copy, Default)]
pub(super) struct MainRows { pub(super) raw: usize, end: usize, base_depth: usize }

pub(super) enum MainStep { Row(usize), Skipped, Done }

impl MainRows {
    /// 每次只消费一行或跳过一个已知子树，复用外层每帧的操作预算。
    pub(super) fn step(&mut self, main: &MainFile, compact: bool, collapsed: impl FnOnce(usize) -> bool, relocate: impl FnOnce(&str) -> bool) -> MainStep {
        if self.raw >= self.end { return MainStep::Done; }
        let raw = self.raw;
        let Some(depth) = main.file.index.scene_view_depth(raw, compact) else {
            self.raw = main.file.index.view_next(raw, compact);
            return MainStep::Skipped;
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
        assert_ne!(last.path, reopened.scene_node(&format!("id-{}", DEPTH - 1)).unwrap().path);
    }
}
