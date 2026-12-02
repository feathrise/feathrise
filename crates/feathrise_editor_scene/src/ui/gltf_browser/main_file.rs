//! 主场景沿用文件目录。仅把 SDK 已识别的摆放节点交给场景的摆放行，保留其余原生层级。

use super::{content::Kind, mounted::MountedFile};
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

pub(crate) struct MainFile {
    pub(super) file: Arc<MountedFile>,
    native_start: usize,
    by_raw: HashMap<usize, Arc<str>>,
    by_id: HashMap<Arc<str>, usize>,
    owners: Vec<Option<Arc<str>>>,
}

impl MainFile {
    pub(crate) fn new(file: Arc<MountedFile>, default_scene: usize, nodes: &BTreeMap<usize, String>) -> Arc<Self> {
        let native_start = (0..file.index.len()).find(|&raw| file.index.get(raw).unwrap().kind != Kind::Animation)
            .unwrap_or(file.index.len());
        let mut by_raw = HashMap::new();
        let mut by_id = HashMap::new();
        let mut owners = vec![None; file.index.len()];
        let mut in_default = false;
        for raw in native_start..file.index.len() {
            let row = file.index.get(raw).unwrap();
            if row.depth == 0 { in_default = row.kind == Kind::Scene && row.index == default_scene; }
            if in_default && matches!(row.kind, Kind::Node | Kind::Joint)
                && let Some(id) = nodes.get(&row.index)
            {
                let id: Arc<str> = Arc::from(id.as_str());
                by_id.insert(id.clone(), raw);
                by_raw.insert(raw, id.clone());
                owners[raw] = Some(id);
            } else if let Some(parent) = file.index.parent(raw) {
                owners[raw] = owners[parent].clone();
            }
        }
        Arc::new(Self { file, native_start, by_raw, by_id, owners })
    }

    pub(super) fn raw_for_placement(&self, id: &str) -> Option<usize> { self.by_id.get(id).copied() }
    /// 只有代表摆放本身的节点能执行整摆放命令；其网格和图元仍有自己的文件属性。
    pub(super) fn placement_at(&self, raw: usize) -> Option<&str> { self.by_raw.get(&raw).map(AsRef::as_ref) }
    pub(crate) fn clip_properties(&self, raw: usize) -> Option<feathrise_editor_animation_model::request::GlbTreeProperties> {
        self.file.index.properties(raw)
    }
    pub(super) fn owner(&self, raw: usize) -> Option<&str> { self.owners.get(raw)?.as_deref() }

    pub(crate) fn animation_names(&self) -> impl Iterator<Item = (usize, &str)> {
        (0..self.native_start).map(|i| (i, self.file.index.get(i).unwrap().name.as_str()))
    }

    /// 摆放行本身由场景负责，其直属 GLB 内容从深度零开始；其他场景的同一节点仍按原文件显示。
    pub(super) fn rows(&self, placement: Option<&str>) -> MainRows {
        match placement {
            None => MainRows { raw: self.native_start, end: self.file.index.len(), base_depth: 0 },
            Some(id) => self.raw_for_placement(id).map_or_else(MainRows::default, |raw| MainRows {
                raw: raw + 1, end: self.file.index.subtree_end(raw).unwrap(),
                base_depth: self.file.index.get(raw).unwrap().depth + 1,
            }),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct MainRows { raw: usize, end: usize, base_depth: usize }

pub(super) enum MainStep { Row { raw: usize, depth: usize }, Skipped, Done }

impl MainRows {
    /// 每次只消费一行或跳过一个已知子树，复用外层每帧的操作预算。
    pub(super) fn step(&mut self, main: &MainFile, collapsed: impl FnOnce(usize) -> bool, relocate: impl FnOnce(&str) -> bool) -> MainStep {
        if self.raw >= self.end { return MainStep::Done; }
        let raw = self.raw;
        // 无组的内嵌摆放仍是文件中原位置的节点；显式移入场景文件夹的摆放才转交场景编排。
        let placement = main.placement_at(raw).is_some_and(relocate);
        self.raw = if placement || collapsed(raw) { main.file.index.subtree_end(raw).unwrap() } else { raw + 1 };
        if placement { MainStep::Skipped }
        else { MainStep::Row { raw, depth: main.file.index.get(raw).unwrap().depth - self.base_depth } }
    }
}
