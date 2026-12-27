//! 每个 GLB 内容项都由源文件与稳定资源编号定位。树负责浏览，属性与组合操作读取同一份选区。

use crate::data::{AnimationDocument, ContentItem, ContentKind, ContentSpan};
use crate::media::AssetPreviewModelTarget;
use bevy::prelude::*;
use std::path::{Path, PathBuf};

/// 虚拟树行换绑时同步更新。拖出动画或材质只读取实际按下的源文件和资源。
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct GlbTreeRow {
    pub path: PathBuf,
    pub item: ContentItem,
}

/// 两个入口共用的属性按钮，只能打开它展示时绑定的那一次选择。
#[derive(Component, Clone, Copy)]
pub struct OpenTreeClip(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlbTreeAction {
    OpenClip,
    /// 图元的材质槽与目标一起冻结，读取引用无需实例化预览模型。
    Preview(AssetPreviewModelTarget, Option<usize>),
}

/// 文件静置变换保留 glTF 原本的矩阵或 TRS；动画检查时使用同一个属性区显示已发布的 TRS。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlbNodeTransform {
    Matrix([f32; 16]),
    Trs(Transform),
}

/// 只物化作者刚点到的一项。查看场景里的引用无需打开该文件、载入第二份模型或扫描全表。
#[derive(Clone, Debug)]
pub struct GlbTreeProperties {
    pub name: String,
    pub kind: &'static str,
    pub section: &'static str,
    pub local: Option<GlbNodeTransform>,
    pub fields: Vec<(&'static str, String)>,
    pub action: Option<GlbTreeAction>,
}

#[derive(Resource, Default)]
pub struct GlbTreeSelection {
    pub path: Option<PathBuf>,
    pub item: Option<ContentItem>,
    pub properties: Option<GlbTreeProperties>,
    /// 外部动作的节点号需等角色绑定发布后转换。换片段可以沿用同一张请求票，因此一并核对片段号。
    pub pending_rig_node: Option<(u64, usize, usize)>,
    pub open: bool,
    pub revision: u64,
    anchor: Option<ContentItem>,
    /// 端点保存源身份；删除片段后它的下一个片段不会继承已删除片段的选中态。
    spans: Vec<ContentSpan>,
}

impl GlbTreeSelection {
    /// 画布和时间轴的主动选骨共用文件节点身份，由当前 GLB 目录补上与树行相同的属性。
    pub fn inspect_animation_node(&mut self, animation: &crate::resources::AnimationEditorState) {
        let Some((path, node)) = animation.source().zip(animation.current().and_then(|s| s.selected_node)) else { return; };
        if let Some(rig) = &animation.rig_preview {
            self.select(rig.request.asset_root.join(&rig.request.host_path), None, false, false, false);
            self.pending_rig_node = Some((rig.ticket, rig.request.clip_index, node));
        } else {
            self.select(path.to_owned(), Some(ContentItem { kind: ContentKind::Node, id: node }), false, false, false);
        }
    }

    pub fn pending_node(&self, path: &Path) -> Option<usize> {
        let item = self.item?;
        (self.properties.is_none() && self.path.as_deref() == Some(path) && item.kind == ContentKind::Node)
            .then_some(item.id)
    }

    /// 工程目录点的是文件主体。即使文件路径相同，也要结束先前的子项检查和多选。
    pub fn clear(&mut self) {
        if self.path.is_some() {
            let revision = self.revision.wrapping_add(1);
            *self = Self { revision, ..Self::default() };
        }
    }

    pub fn select(&mut self, path: PathBuf, item: Option<ContentItem>, ctrl: bool, shift: bool, open: bool) {
        self.pending_rig_node = None;
        if self.path.as_ref() != Some(&path) || item.is_none() {
            self.spans.clear();
            self.anchor = None;
        }
        self.path = Some(path);
        self.item = item;
        self.properties = None;
        self.open = open;
        self.revision = self.revision.wrapping_add(1);
        let Some(item) = item else { return; };
        if !ctrl { self.spans.clear(); }
        let anchor = self.anchor.filter(|old| shift && old.kind == item.kind).unwrap_or(item);
        self.anchor = Some(anchor);
        if ctrl && !shift && self.contains_item(item) {
            // 区间可能因 Ctrl+Shift 而重叠，因此应从每个命中区间去掉这一项。
            let mut splits = Vec::new();
            self.spans.retain(|s| {
                if s.kind != item.kind || !(s.first..=s.last).contains(&item.id) { return true; }
                if s.first < item.id { splits.push(ContentSpan { last: item.id - 1, ..*s }); }
                if s.last > item.id { splits.push(ContentSpan { first: item.id + 1, ..*s }); }
                false
            });
            self.spans.extend(splits);
        } else {
            self.spans.push(ContentSpan { kind: item.kind, first: anchor.id.min(item.id), last: anchor.id.max(item.id) });
        }
    }

    /// 树根与子项都按真实资产根和相对文件名核对来源。
    pub fn matches_file(&self, root: &Path, relative: &str) -> bool {
        self.path.as_deref().and_then(|path| path.strip_prefix(root).ok()) == Some(Path::new(relative))
    }

    pub fn properties_for(&self, root: &Path, relative: &str) -> Option<&GlbTreeProperties> {
        self.matches_file(root, relative).then_some(self.properties.as_ref()).flatten()
    }

    pub fn has_items(&self) -> bool { !self.spans.is_empty() }

    pub fn single_item(&self) -> Option<ContentItem> {
        let item = self.item?;
        matches!(self.spans.as_slice(), [span] if span.kind == item.kind && span.first == item.id && span.last == item.id).then_some(item)
    }

    pub fn only_animations(&self) -> bool {
        self.has_items() && self.spans.iter().all(|s| s.kind == ContentKind::Animation)
    }

    pub fn contains(&self, path: &Path, item: ContentItem) -> bool {
        self.path.as_deref() == Some(path) && self.contains_item(item)
    }

    fn contains_item(&self, item: ContentItem) -> bool {
        self.spans.iter().any(|s| s.kind == item.kind && (s.first..=s.last).contains(&item.id))
    }

    pub fn all_of_kind(&mut self, doc: &AnimationDocument, kind: ContentKind) {
        let count = doc.content_count(kind);
        if count == 0 { return; }
        let (first, last) = if kind == ContentKind::Animation {
            let a = doc.clips[0].source_index;
            let b = doc.clips[count - 1].source_index;
            (a.min(b), a.max(b))
        } else { (0, count - 1) };
        self.spans.retain(|s| s.kind != kind);
        self.spans.push(ContentSpan { kind, first, last });
        self.revision = self.revision.wrapping_add(1);
        self.open = false;
    }

    /// 原导出/剪贴板使用冻结文档中的行区间。只按所选稳定区间二分片段，不遍历模型。
    pub fn document_spans(&self, path: &Path, doc: &AnimationDocument) -> Vec<ContentSpan> {
        if self.path.as_deref() != Some(path) { return Vec::new(); }
        self.spans.iter().filter_map(|s| {
            if s.kind != ContentKind::Animation {
                return (s.last < doc.content_count(s.kind)).then_some(*s);
            }
            // 树可以倒序显示，区间按作者稳定编号保存；升降序都只查端点，不在输入帧展开整份选区。
            let descending = doc.clips.first().zip(doc.clips.last()).is_some_and(|(a, b)| a.source_index > b.source_index);
            let first = doc.clips.partition_point(|c| if descending { c.source_index > s.last } else { c.source_index < s.first });
            let end = doc.clips.partition_point(|c| if descending { c.source_index >= s.first } else { c.source_index <= s.last });
            (first < end).then(|| ContentSpan { first, last: end - 1, ..*s })
        }).collect()
    }
}
