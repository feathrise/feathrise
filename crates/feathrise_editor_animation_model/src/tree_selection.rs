//! 每个 GLB 内容项都由源文件与稳定资源编号定位。树负责浏览，属性与组合操作读取同一份选区。

use crate::data::{AnimationDocument, ContentItem, ContentKind, ContentSpan};
use crate::media::AssetPreviewModelTarget;
use bevy::prelude::*;
use std::{path::{Path, PathBuf}, sync::Arc};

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

/// 文件级选择复用目录投影的后台槽。Ctrl 增减只能作用于上一次完整结果。
#[derive(Clone)]
enum FileEdit {
    All(ContentSpan),
    Toggle(ContentItem),
    /// 追加框选只冻结原行与目录，在原工作槽把它们转换成节点区间。
    Append(Arc<dyn Fn() -> Option<Arc<[ContentSpan]>> + Send + Sync>),
}

fn remove_item(spans: &mut Vec<ContentSpan>, item: ContentItem, document: Option<&AnimationDocument>) -> bool {
    // 区间可能因 Ctrl+Shift 而重叠，因此应从每个命中区间去掉这一项。
    // 全选减项直接以相邻真实片段为新边界，历史空洞不会变成一段虚构的选择。
    let (mut left, mut right) = (item.id.checked_sub(1), item.id.checked_add(1));
    if item.kind == ContentKind::Animation && let Some(doc) = document {
        let descending = doc.clips.first().zip(doc.clips.last()).is_some_and(|(a,b)| a.source_index>b.source_index);
        let Some(i) = doc.clip_position(item.id) else { return false; };
        left = i.checked_sub(1).map(|i| doc.clips[i].source_index);
        right = doc.clips.get(i+1).map(|c| c.source_index);
        if descending { std::mem::swap(&mut left, &mut right); }
    }
    let mut splits = Vec::new();
    spans.retain(|s| {
        if s.kind != item.kind || !(s.first..=s.last).contains(&item.id) { return true; }
        if let Some(last) = left.filter(|n| *n >= s.first) { splits.push(ContentSpan { last, ..*s }); }
        if let Some(first) = right.filter(|n| *n <= s.last) { splits.push(ContentSpan { first, ..*s }); }
        false
    });
    spans.extend(splits);
    true
}

fn full_span(doc: &AnimationDocument, kind: ContentKind) -> Option<ContentSpan> {
    let count = doc.content_count(kind);
    if count == 0 { return None; }
    let (first, last) = if kind == ContentKind::Animation {
        let a = doc.clips[0].source_index;
        let b = doc.clips[count - 1].source_index;
        (a.min(b), a.max(b))
    } else { (0, count - 1) };
    Some(ContentSpan { kind, first, last })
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
    spans: Arc<[ContentSpan]>,
    /// 目录单选、可见多选与 Ctrl+A 共享原草稿身份。新草稿可能先于目录到达。
    projection_document: Option<std::sync::Weak<AnimationDocument>>,
    file_edits: std::collections::VecDeque<FileEdit>,
    /// 可见行的真实身份已在目录任务中排序、去重。多选很大时输入帧只借用结果。
    visible: Option<(Arc<[ContentSpan]>, usize)>,
    projected_revision: u64,
    pub projecting: bool,
    /// 文件级全选可包含折叠行。普通 Ctrl 继续编辑此稳定区间，Shift 回到可见行。
    pub explicit_all: bool,
    unrepresented_rows: bool,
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
            self.projection_document = animation.current().map(|s| Arc::downgrade(&s.document));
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
        if self.explicit_all && ctrl && !shift && self.path.as_ref() == Some(&path)
            && self.projection_document.is_some() && let Some(item) = item
        {
            self.item = Some(item);
            self.anchor = Some(item);
            self.properties = None;
            self.open = open;
            self.queue_file_edit(FileEdit::Toggle(item));
            return;
        }
        self.file_edits.clear();
        self.visible = None;
        self.projecting = false;
        self.unrepresented_rows = false;
        self.projection_document = None;
        if !ctrl || shift || self.path.as_ref() != Some(&path) || item.is_none() { self.explicit_all = false; }
        if self.path.as_ref() != Some(&path) || item.is_none() {
            self.spans = Arc::default();
            self.anchor = None;
        }
        self.path = Some(path);
        self.item = item;
        self.properties = None;
        self.open = open;
        self.revision = self.revision.wrapping_add(1);
        let Some(item) = item else { return; };
        let mut spans = if ctrl { self.spans.to_vec() } else { Vec::new() };
        let anchor = self.anchor.filter(|old| shift && old.kind == item.kind && item.kind != ContentKind::Node).unwrap_or(item);
        self.anchor = Some(anchor);
        if ctrl && !shift && self.contains_item(item) {
            remove_item(&mut spans, item, None);
        } else {
            let mut range = ContentSpan { kind: item.kind, first: anchor.id.min(item.id), last: anchor.id.max(item.id) };
            if ctrl && shift {
                spans.retain(|old| {
                    if old.kind != range.kind || old.last < range.first || range.last < old.first { return true; }
                    range.first = range.first.min(old.first);
                    range.last = range.last.max(old.last);
                    false
                });
            }
            spans.push(range);
        }
        self.spans = spans.into();
    }

    /// 树根与子项都按真实资产根和相对文件名核对来源。
    pub fn matches_file(&self, root: &Path, relative: &str) -> bool {
        self.path.as_deref().and_then(|path| path.strip_prefix(root).ok()) == Some(Path::new(relative))
    }

    pub fn properties_for(&self, root: &Path, relative: &str) -> Option<&GlbTreeProperties> {
        self.matches_file(root, relative).then_some(self.properties.as_ref()).flatten()
    }

    /// 独立目录按实际点击时的草稿授权。Ctrl+A 的增减仍由原投影持有版本。
    pub fn bind_primary(&mut self, document: Option<std::sync::Weak<AnimationDocument>>) {
        if self.projection_document.is_none() && self.item.is_some() {
            self.projection_document = document;
        }
    }

    /// 新目录只复核过主行。重建单选并撤回旧投影和文件队列，绝不换绑旧区间。
    pub fn retain_verified_primary(&mut self, document: Option<std::sync::Weak<AnimationDocument>>) -> bool {
        if self.projecting || self.unrepresented_rows || self.item.is_some_and(|item| !self.contains_item(item)) {
            // 未完整交付的组和刚被 Ctrl 剔除的行都不能变成可提交的单选。
            self.clear();
            return false;
        }
        let Some(path) = self.path.clone() else { return false; };
        self.select(path, self.item, false, false, self.open);
        self.bind_primary(document);
        true
    }

    pub fn begin_visible(&mut self) {
        self.begin_visible_in(None);
    }

    pub fn begin_visible_in(&mut self, document: Option<std::sync::Weak<AnimationDocument>>) {
        self.projection_document = document;
        self.file_edits.clear();
        self.spans = Arc::default();
        self.visible = None;
        self.explicit_all = false;
        self.projecting = true;
    }

    pub fn finish_visible(&mut self, spans: Arc<[ContentSpan]>, count: usize, all_represented: bool) {
        self.unrepresented_rows = !all_represented;
        if self.explicit_all {
            self.file_edits.pop_front();
            if !all_represented { self.file_edits.clear(); }
        }
        self.visible = Some((spans, count));
        self.projecting = !self.file_edits.is_empty();
        self.revision = self.revision.wrapping_add(1);
        self.projected_revision = self.revision;
    }

    pub fn visible_count(&self) -> Option<usize> { self.visible.as_ref().map(|(_, n)| *n) }

    /// 画布标记按绘制预算从末端取节点。二分跳过其他类别，无须展开全选或扫描全部区间。
    pub fn file_nodes(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let spans = if self.explicit_all { self.selected() } else { &[] };
        let start = spans.partition_point(|s| s.kind < ContentKind::Node);
        let end = spans.partition_point(|s| s.kind <= ContentKind::Node);
        spans[start..end].iter().flat_map(|s| s.first..=s.last)
    }

    fn selected(&self) -> &[ContentSpan] {
        self.visible.as_ref().map_or(self.spans.as_ref(), |(spans, _)| spans.as_ref())
    }

    pub fn has_items(&self) -> bool { !self.projecting && !self.unrepresented_rows && !self.selected().is_empty() }

    pub fn single_item(&self) -> Option<ContentItem> {
        if self.projecting || self.unrepresented_rows { return None; }
        let item = self.item?;
        matches!(self.selected(), [span] if span.kind == item.kind && span.first == item.id && span.last == item.id).then_some(item)
    }

    pub fn only_animations(&self) -> bool {
        self.only_kind(ContentKind::Animation)
    }

    pub fn includes(&self, kind: ContentKind) -> bool {
        if !self.has_items() { return false; }
        if let Some((rows, _)) = &self.visible {
            return rows.binary_search_by_key(&kind, |s| s.kind).is_ok();
        }
        self.spans.iter().any(|s| s.kind == kind)
    }

    pub fn only_kind(&self, kind: ContentKind) -> bool {
        if self.projecting || self.unrepresented_rows { return false; }
        if let Some((rows, _)) = &self.visible {
            return rows.first().is_some_and(|s| s.kind == kind) && rows.last().is_some_and(|s| s.kind == kind);
        }
        self.has_items() && self.spans.iter().all(|s| s.kind == kind)
    }

    pub fn contains(&self, path: &Path, item: ContentItem) -> bool {
        self.path.as_deref() == Some(path) && self.contains_item(item)
    }

    fn contains_item(&self, item: ContentItem) -> bool {
        if let Some((rows, _)) = &self.visible {
            let index = rows.partition_point(|s| (s.kind, s.last) < (item.kind, item.id));
            return rows.get(index).is_some_and(|s| s.kind == item.kind && s.first <= item.id);
        }
        self.spans.iter().any(|s| s.kind == item.kind && (s.first..=s.last).contains(&item.id))
    }

    pub fn all_in_document(&mut self, doc: &Arc<AnimationDocument>, kind: ContentKind) {
        if self.unrepresented_rows || self.projecting && !self.explicit_all { return; }
        // 换代后再按 Ctrl+A 也不能把旧投影中的其他类别带回新目录。排队中的增减选仍按顺序结算。
        if !self.same_draft(doc) || !self.projecting && !self.projection_current() {
            self.clear();
            return;
        }
        if self.only_kind(kind) || !self.projecting && self.selected().is_empty() {
            self.all_of_kind(doc, kind);
            self.projection_document = Some(Arc::downgrade(doc));
        } else if let Some(span) = full_span(doc, kind) {
            self.projection_document = Some(Arc::downgrade(doc));
            self.open = false;
            self.queue_file_edit(FileEdit::All(span));
        }
    }

    /// 纯类别全选只需首尾两个身份。混选保留其他类别，由上面的文件入口交给目录任务。
    pub fn all_of_kind(&mut self, doc: &AnimationDocument, kind: ContentKind) {
        let Some(span) = full_span(doc, kind) else { return; };
        self.begin_visible();
        self.spans = Arc::from([span]);
        self.explicit_all = true;
        self.finish_visible(self.spans.clone(), doc.content_count(kind), true);
        self.open = false;
    }

    pub fn append_viewport_nodes(&mut self, node: usize,
        project: impl Fn() -> Option<Arc<[ContentSpan]>> + Send + Sync + 'static) {
        self.pending_rig_node = None;
        self.item = Some(ContentItem { kind: ContentKind::Node, id: node });
        self.anchor = self.item;
        self.open = false;
        self.queue_file_edit(FileEdit::Append(Arc::new(project)));
    }

    fn queue_file_edit(&mut self, edit: FileEdit) {
        self.explicit_all = true;
        self.projecting = true;
        self.file_edits.push_back(edit);
        self.revision = self.revision.wrapping_add(1);
        // 一个区间最多拆成两段。多区间不在输入帧复制、筛选或排序。
        if self.selected().len() <= 1 && self.file_edits.len() == 1
            && !matches!(self.file_edits.front(), Some(FileEdit::Append(_))) {
            let (spans, count, valid) = self.file_edit().unwrap()();
            self.finish_visible(spans, count, valid);
        }
    }

    /// 保留队首直到原版本被采用。连续 Ctrl 的结果即使迟到，也不能越过前一次增减。
    pub fn file_edit(&self) -> Option<impl FnOnce() -> (Arc<[ContentSpan]>, usize, bool) + Send + 'static + use<>> {
        let edit = self.file_edits.front()?.clone();
        let source = self.projection_document.clone()?;
        let prior = self.visible.as_ref().map_or_else(|| self.spans.clone(), |(rows, _)| rows.clone());
        Some(move || {
            let invalid = || (Arc::default(), 0, false);
            let Some(doc) = source.upgrade() else { return invalid(); };
            let mut spans = prior.to_vec();
            match edit {
                FileEdit::All(span) => {
                    spans.retain(|s| s.kind != span.kind);
                    spans.push(span);
                }
                FileEdit::Toggle(item) => {
                    if spans.iter().any(|s| s.kind == item.kind && (s.first..=s.last).contains(&item.id)) {
                        if !remove_item(&mut spans, item, Some(&doc)) { return invalid(); }
                    } else {
                        spans.push(ContentSpan { kind:item.kind, first:item.id, last:item.id });
                    }
                }
                FileEdit::Append(project) => {
                    let Some(added) = project() else { return invalid(); };
                    spans.extend_from_slice(&added);
                }
            }
            spans.sort_unstable_by_key(|s| (s.kind, s.first));
            // 框内可含原已选节点。合并重叠才能保持区间末端有序并避免重复计数。
            spans.dedup_by(|next, prev| {
                if next.kind != prev.kind || next.first > prev.last { return false; }
                prev.last = prev.last.max(next.last);
                true
            });
            let Ok(rows) = doc.tree_rows_checked(&spans, || false) else { return invalid(); };
            let count = rows.iter().map(|s| s.last - s.first + 1).sum();
            (spans.into(), count, true)
        })
    }

    fn projection_current(&self) -> bool {
        self.visible.is_none() || self.projected_revision == self.revision
    }

    fn same_draft(&self, doc: &AnimationDocument) -> bool {
        self.projection_document.as_ref().is_none_or(|old| std::ptr::eq(old.as_ptr(), doc))
    }

    /// 属性按钮会单独推进修订。打开主项只核对文件和草稿，批量操作还须复核整组投影。
    pub fn matches_document(&self, path: &Path, doc: &AnimationDocument) -> bool {
        self.path.as_deref() == Some(path) && self.same_draft(doc)
    }

    /// 目录换代只复核主项，不会为其余可见行重新授权。
    pub fn projection_matches(&self, doc: &AnimationDocument) -> bool {
        self.matches_document(doc.source_path(), doc) && !self.projecting && self.projection_current()
    }

    /// 交互命令按会话路径与本次文档一起冻结。历史或剪贴板保活旧草稿不能赋予新草稿操作权。
    pub fn frozen_spans_in(&self, path: &Path, doc: &AnimationDocument) -> Arc<[ContentSpan]> {
        if !self.same_draft(doc) { return Arc::default(); }
        self.frozen_spans(path)
    }

    /// 输入帧只冻结稳定身份。目录投影无论包含多少非连续行都只增加一次引用。
    pub fn frozen_spans(&self, path: &Path) -> Arc<[ContentSpan]> {
        if self.path.as_deref() != Some(path) || self.projecting || self.unrepresented_rows
            || !self.projection_current()
            || self.projection_document.as_ref().is_some_and(|doc| doc.strong_count() == 0) { return Arc::default(); }
        self.visible.as_ref().map_or_else(|| self.spans.clone(), |(rows, _)| rows.clone())
    }

    /// 同步消费者兼容入口。交互命令应冻结选区后在工作槽调用 tree_rows_checked。
    pub fn document_spans(&self, path: &Path, doc: &AnimationDocument) -> Arc<[ContentSpan]> {
        doc.tree_rows_checked(&self.frozen_spans_in(path, doc), || false).unwrap_or_default().into()
    }
}

impl AnimationDocument {
    /// 将树上的稳定动画编号映射到同一冻结草稿。逆序和稀疏编号只二分区间端点。
    pub fn tree_rows_checked(&self, frozen: &[ContentSpan], cancelled: impl Fn() -> bool)
        -> Result<Vec<ContentSpan>,String>
    {
        let mut rows = Vec::with_capacity(frozen.len());
        for s in frozen {
            if cancelled() { return Err("已取消选区解析".into()); }
            if s.first > s.last { return Err("来源内容已改变，请重新选择".into()); }
            let span = if s.kind == ContentKind::Animation {
                let position = |id| self.clip_position(id).ok_or("所选动画已变化，请重新选择");
                let a = position(s.first)?;
                let b = if s.first == s.last { a } else { position(s.last)? };
                ContentSpan { first: a.min(b), last: a.max(b), ..*s }
            } else {
                if s.last >= self.content_count(s.kind) { return Err("来源内容已改变，请重新选择".into()); }
                *s
            };
            rows.push(span);
        }
        if cancelled() { return Err("已取消选区解析".into()); }
        Ok(rows)
    }
}
