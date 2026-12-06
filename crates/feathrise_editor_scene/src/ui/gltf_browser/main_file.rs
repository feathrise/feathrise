//! 主场景沿用文件目录。仅把 SDK 已识别的摆放节点交给场景的摆放行，保留其余原生层级。

use super::{content::{Index, Kind}, mounted::{BuiltinPart, MountedFile}};
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

pub(crate) struct MainFile {
    pub(super) file: Arc<MountedFile>,
    draft_geometry: Arc<MountedFile>,
    draft_node: Arc<MountedFile>,
    native_start: usize,
    by_raw: HashMap<usize, Arc<str>>,
    by_id: HashMap<Arc<str>, Option<usize>>,
    owners: Vec<Option<Arc<str>>>,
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
                by_id.insert(id.clone(), Some(raw));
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
        let draft_geometry = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(true)));
        let draft_node = MountedFile::new(file.path.clone(), Arc::new(Index::builtin(false)));
        Arc::new(Self { file, draft_geometry, draft_node, native_start, by_raw, by_id, owners })
    }

    pub(super) fn draft_builtin(&self, target: &ScenePlacementAssetTarget) -> &Arc<MountedFile> {
        // 灯具和风区保存为无网格节点，创建后先用同结构的叶节点绑定作者记录。
        if crate::authoring::is_builtin_mesh(target) { &self.draft_geometry } else { &self.draft_node }
    }

    pub(super) fn raw_for_placement(&self, id: &str) -> Option<usize> { self.by_id.get(id).copied().flatten() }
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
