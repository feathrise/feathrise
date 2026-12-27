//! 文件自身的 GLB 目录。场景中的模型引用和独立标签都从此处取得行、资源身份和层级。

use serde::Deserialize;
use feathrise_editor_animation_model::data::{AnimationDocument, ContentItem, ContentKind, GlbResourceId};
use feathrise_editor_animation_model::request::SourceAnimationClip;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    fs::File,
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
};

pub mod presentation;
mod properties;
mod statistics;
pub use statistics::{DiskSummary, ModelStatistics, model_statistics};
pub use presentation::localized;
pub use properties::NodeInfo;

/// 树行按可见列生成标题；详情、检索和源绑定保留完整原名。
const CAPTION_CHARS: usize = 192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Animation,
    Scene,
    Node,
    Joint,
    Mesh(usize),
    Primitive { mesh: usize },
    Skin(usize),
    Material,
    Texture,
    Image,
    Camera,
    Resources(ContentKind),
    LooseNodes,
    LooseAssets,
}

impl Kind {
    /// 两棵树都按文件目录识别材质，分组和明细执行相同的文件操作。
    pub fn is_material(self) -> bool {
        matches!(self, Self::Resources(ContentKind::Material) | Self::Material)
    }

    fn is_tree_detail(self) -> bool {
        !matches!(self, Self::Animation | Self::Scene | Self::Node | Self::Joint | Self::LooseNodes)
    }
}

pub struct Row {
    pub kind: Kind,
    pub index: usize,
    pub name: String,
    pub depth: usize,
}

impl Row {
    /// 组合操作继续使用原作者数据的标识；同名资源、跨场景重复出现的节点均不靠名称匹配。
    pub fn content_item(&self) -> Option<ContentItem> {
        let kind = match self.kind {
            Kind::Animation => ContentKind::Animation,
            Kind::Node | Kind::Joint => ContentKind::Node,
            Kind::Skin(_) => ContentKind::Skin,
            Kind::Material => ContentKind::Material,
            Kind::Texture => ContentKind::Texture,
            Kind::Image => ContentKind::Image,
            Kind::Camera => ContentKind::Camera,
            _ => return None,
        };
        Some(ContentItem { kind, id: self.index })
    }
}

/// 不可变的深度优先文件索引。子树结束和直接父级在后台建立，展开或选择时不必反向扫整份模型。
pub struct Index {
    rows: Vec<Row>,
    ends: Vec<usize>,
    parents: Vec<usize>,
    node_rows: Vec<usize>,
    // 同一目录的多个主场景视图共用地址令牌；仅后台建视图时访问，不在交互帧加锁。
    node_identities: Mutex<HashMap<usize, Arc<()>>>,
    mesh_rows: HashMap<usize, usize>,
    skin_rows: HashMap<usize, usize>,
    // 仅显示顺序与编码顺序不同时保存映射。常规目录的动作行号就是文件序号。
    clip_order: Vec<usize>,
    scene_zero: Range<usize>,
    default_scene: usize,
    scenes: Range<usize>,
    loose_nodes: Range<usize>,
    default_folds: Vec<usize>,
    compact_branches: Vec<bool>,
    long_names: HashMap<usize, Option<String>>,
    scene_metadata_node: Option<usize>,
    details: properties::Details,
    // 原始 JSON 建树时缓存草稿叠加前的摘要。属性任务仍须校验所选磁盘版本的内容指纹。
    pub disk_summary: Option<Arc<DiskSummary>>,
}

impl Index {
    /// 草稿沿用正式目录的节点结构，只有内置网格才有网格和图元子行。
    pub fn builtin(has_mesh: bool) -> Self {
        let cancel = AtomicBool::new(false);
        let mut rows = Vec::new();
        Build::push(&mut rows, Kind::Node, 0, "", 0);
        let mut primitives = Vec::new();
        if has_mesh {
            let mesh = Mesh { name: String::new(), primitives: vec![Default::default()] };
            Build::mesh(&mut rows, 0, &mesh, 1, &cancel).expect("固定的内置网格目录有效");
            primitives.push(mesh.into_details());
        }
        let mut index = Self::new(rows, &cancel).expect("固定的内置节点目录有效");
        index.details.primitives = primitives;
        index
    }

    pub fn new(rows: Vec<Row>, cancel: &AtomicBool) -> Result<Self, String> {
        let mut ends = vec![rows.len(); rows.len()];
        let mut parents = Vec::with_capacity(rows.len());
        let mut node_rows = Vec::new();
        let mut mesh_rows = HashMap::new();
        let mut skin_rows = HashMap::new();
        let mut scene_zero_start = None;
        let mut scenes = None;
        let mut loose_root = None;
        let mut default_folds = Vec::new();
        let mut compact_branches = vec![false; rows.len()];
        let mut long_names = HashMap::new();
        let mut ancestors: Vec<usize> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            active(cancel)?;
            while ancestors.last().is_some_and(|&parent| rows[parent].depth >= row.depth) {
                ends[ancestors.pop().unwrap()] = index;
            }
            if row.kind == Kind::Scene {
                // 公共目录把各 glTF 场景集中排在动画之后，原始索引继续用于源文件操作。
                scenes = Some((scenes.map_or(index, |(first, _)| first), index));
                if row.index == 0 { scene_zero_start = Some(index); }
            }
            if row.kind == Kind::LooseNodes { loose_root = Some(index); }
            if matches!(row.kind, Kind::Mesh(_)) { mesh_rows.entry(row.index).or_insert(index); }
            if matches!(row.kind, Kind::Skin(_)) { skin_rows.entry(row.index).or_insert(index); }
            if matches!(row.kind, Kind::Resources(_)) { default_folds.push(index); }
            if row.name.chars().nth(CAPTION_CHARS).is_some() {
                // 标题只需首段，完整长名的小写搜索文本在后台建立，纯小写名称继续借用原串。
                let folded = row.name.to_lowercase();
                long_names.insert(index, (folded != row.name).then_some(folded));
            }
            parents.push(ancestors.last().copied().unwrap_or(usize::MAX));
            if !row.kind.is_tree_detail() && let Some(&parent) = ancestors.last() {
                compact_branches[parent] = true;
            }
            ancestors.push(index);
            // 一个节点可出现在多个 glTF 场景；画布选骨优先定位第一个场景里的那一行。
            if matches!(row.kind, Kind::Node | Kind::Joint) {
                if node_rows.len() <= row.index { node_rows.resize(row.index + 1, usize::MAX); }
                if node_rows[row.index] == usize::MAX { node_rows[row.index] = index; }
            }
        }
        let scene_zero = scene_zero_start.map_or(0..0, |raw| raw..ends[raw]);
        let scenes = scenes.map_or(0..0, |(first, last)| first..ends[last]);
        let loose_nodes = loose_root.map_or(0..0, |root| root..ends[root]);
        let clips = &rows[..rows.partition_point(|row| row.kind == Kind::Animation)];
        let mut clip_order = Vec::new();
        if !clips.is_sorted_by_key(|row| row.index) {
            clip_order.extend(0..clips.len());
            clip_order.sort_unstable_by_key(|&raw| clips[raw].index);
        }
        Ok(Self { loose_nodes, rows, ends, parents, node_rows, node_identities: Mutex::new(HashMap::new()), mesh_rows, skin_rows, clip_order, scene_zero, default_scene: 0, scenes, default_folds, compact_branches,
            long_names, scene_metadata_node: None, details: Default::default(), disk_summary: None })
    }

    pub fn scene_zero(&self) -> Range<usize> { self.scene_zero.clone() }
    pub fn default_scene(&self) -> usize { self.default_scene }

    /// 主场景按源文件的默认场景装载；普通 GLB 引用仍显式采用 Scene0。
    pub fn use_default_scene(&mut self) -> Result<(), String> {
        if self.scenes.is_empty() { return Ok(()); }
        let root = self.scenes.clone().find(|&raw| {
            let row = &self.rows[raw];
            row.kind == Kind::Scene && row.index == self.default_scene
        }).ok_or("主场景的默认场景索引无效")?;
        self.scene_zero = root..self.ends[root];
        for raw in self.scene_zero.clone() {
            let row = &self.rows[raw];
            if matches!(row.kind, Kind::Node | Kind::Joint) { self.node_rows[row.index] = raw; }
            if matches!(row.kind, Kind::Skin(_)) && !self.skin_rows.get(&row.index)
                .is_some_and(|current| self.scene_zero.contains(current)) {
                self.skin_rows.insert(row.index, raw);
            }
            if matches!(row.kind, Kind::Mesh(_)) && !self.mesh_rows.get(&row.index)
                .is_some_and(|&current| self.scene_zero.contains(&current))
            {
                self.mesh_rows.insert(row.index, raw); // 默认场景中同网格多次出现时仍定位首个实例。
            }
        }
        Ok(())
    }
    /// 场景树统一显示 Scene0 的根节点和公共资源，省略场景容器与其他场景。
    pub fn tree_depth(&self, raw: usize) -> Option<usize> {
        let row = self.get(raw)?;
        if self.scene_zero.contains(&raw) { return row.depth.checked_sub(1); }
        (!self.scenes.contains(&raw)).then_some(row.depth)
    }

    /// 在被隐藏的目录区间只前进到下一段，避免逐项扫描其他 glTF 场景。
    pub fn tree_next(&self, raw: usize) -> usize {
        if self.scenes.contains(&raw) && !self.scene_zero.contains(&raw) {
            if raw < self.scene_zero.start { self.scene_zero.start } else { self.scenes.end }
        } else { raw + 1 }
    }

    /// 精简模式只筛选文件明细。对象及关节留在原层级，原始资源编号供作者操作继续使用。
    pub fn view_depth(&self, raw: usize, compact: bool) -> Option<usize> {
        if compact && self.get(raw)?.kind.is_tree_detail() { return None; }
        self.tree_depth(raw)
    }

    /// 场景树和查找共用分支筛选。精简时整支跳过未挂接节点，独立 GLB 仍可检查这些源节点。
    fn scene_skip(&self, raw: usize, compact: bool) -> Option<usize> {
        if compact && self.loose_nodes.contains(&raw) { return Some(self.loose_nodes.end); }
        self.scene_metadata_node.is_some_and(|node|
            self.get(raw).is_some_and(|row| row.kind == Kind::Node && row.index == node))
            .then_some(raw + 1)
    }

    pub fn scene_row(&self, raw: usize, compact: bool) -> Result<usize, usize> {
        if let Some(next) = self.scene_skip(raw, compact) { return Err(next); }
        self.view_depth(raw, compact).ok_or_else(|| self.view_next(raw, compact))
    }

    /// 精简时网格和图元仍可由所属对象承接选中，未挂接分支没有场景对象可承接。
    pub fn scene_selection_valid(&self, raw: usize, compact: bool) -> bool {
        self.scene_skip(raw, compact).is_none() && self.tree_depth(raw).is_some()
    }

    pub fn view_next(&self, raw: usize, compact: bool) -> usize {
        if compact && self.get(raw).is_some_and(|row| row.kind.is_tree_detail()) {
            // 网格及资源类别的后代都是明细，可以随父行整个跳过。
            return self.ends[raw];
        }
        self.tree_next(raw)
    }

    pub fn view_has_children(&self, raw: usize, compact: bool) -> bool {
        if compact { self.compact_branches.get(raw) == Some(&true) } else { self.has_children(raw) }
    }

    pub fn view_target(&self, raw: usize, compact: bool) -> Option<usize> {
        if self.view_depth(raw, compact).is_some() { return Some(raw); }
        if !compact || self.tree_depth(raw).is_none() { return None; }
        self.node_row(self.owner_node(raw)?).filter(|&owner| self.view_depth(owner, compact).is_some())
    }
    pub fn is_scene_zero_row(&self, raw: usize) -> bool { self.scene_zero.contains(&raw) }
    /// 场景实例和打开的 GLB 点到同一表面时都选中所属对象，骨骼下的网格按树模式定位。
    pub fn viewport_node_row(&self, node: usize, compact: bool) -> Option<usize> {
        let owner = self.node_row(node).filter(|&raw| self.is_scene_zero_row(raw))?;
        if compact || self.get(owner)?.kind == Kind::Node { Some(owner) } else { self.scene_mesh_row(node) }
    }

    pub fn scene_mesh_row(&self, node: usize) -> Option<usize> {
        // 公共目录总将节点挂载的网格列在其首个子行。仅 Scene0 实例拥有对应的画布对象。
        let owner = self.node_row(node)?;
        let raw = owner + 1;
        (self.is_scene_zero_row(raw) && matches!(self.get(raw)?.kind, Kind::Mesh(_))
            && self.parent(raw) == Some(owner)).then_some(raw)
    }
    pub fn mesh_row(&self, mesh: usize) -> Option<usize> { self.mesh_rows.get(&mesh).copied() }

    /// 体检和依赖按原数组编号定位。资源组的子项连续排列，只查询固定的分组表，不扫描虚拟行。
    pub fn resource_row(&self, id: GlbResourceId) -> Option<usize> {
        let raw = match id.kind {
            "nodes" => self.node_row(id.index)?,
            "meshes" => self.mesh_row(id.index)?,
            "skins" => *self.skin_rows.get(&id.index)?,
            "animations" => {
                let raw = self.clip_order.get(id.index).copied().unwrap_or(id.index);
                self.source_clip(raw)?;
                raw
            }
            _ => {
                let group = self.default_folds.iter().copied().find(|&raw|
                    matches!(self.rows[raw].kind, Kind::Resources(kind) if kind.key() == id.kind))?;
                let raw = group.checked_add(1)?.checked_add(id.index)?;
                let item = self.get(raw)?.content_item()?;
                if item.kind.key() != id.kind || item.id != id.index { return None; }
                raw
            }
        };
        self.tree_depth(raw).map(|_| raw)
    }

    /// 多图元网格只接受用户明确选中的图元，不能擅自把形态键加在第一个图元。
    pub fn morph_row(&self, node: usize, requested: Option<usize>) -> Option<usize> {
        let mesh = self.scene_mesh_row(node)?;
        let row = self.get(mesh)?;
        let primitive = requested.or_else(|| (row.kind == Kind::Mesh(1)).then_some(0))?;
        let raw = (mesh + 1).checked_add(primitive)?;
        let item = self.get(raw)?;
        (self.parent(raw) == Some(mesh) && item.index == primitive
            && self.is_triangle_list(row.index, primitive)).then_some(raw)
    }

    pub fn search_label(&self, raw: usize, locale: feathrise_editor_ui::localization::EditorLocale) -> Option<String> {
        Some(self.get(raw)?.label(locale).0)
    }
    pub fn full_name(&self, raw: usize) -> Option<&str> {
        let name = &self.get(raw)?.name;
        (!name.is_empty()).then_some(name)
    }
    pub fn extended_search_name(&self, raw: usize) -> Option<&str> {
        Some(self.long_names.get(&raw)?.as_deref().unwrap_or(&self.get(raw)?.name))
    }
    /// 文件目录按「对象、直属网格、父节点…」提供别名，不依赖场景专用的摆放绑定。
    pub fn next_search_alias(&self, raw: usize, current: usize) -> Option<usize> {
        if current == raw {
            if !matches!(self.get(raw)?.kind, Kind::Node | Kind::Joint) { return None; }
            let mesh = raw + 1;
            return (self.parent(mesh) == Some(raw) && matches!(self.get(mesh)?.kind, Kind::Mesh(_))).then_some(mesh);
        }
        let child = if current == raw + 1 { raw } else { current };
        self.parent(child).filter(|&i| matches!(self.rows[i].kind, Kind::Node | Kind::Joint))
    }
    pub fn search_path(&self, raw: usize) -> Option<String> { self.ancestor_path(raw, true) }
    pub fn full_path(&self, raw: usize) -> Option<String> { self.ancestor_path(raw, false) }

    fn ancestor_path(&self, raw: usize, caption: bool) -> Option<String> {
        self.get(raw)?;
        let mut ancestors = Vec::new();
        let mut next = self.parent(raw);
        while let Some(parent) = next {
            let row = self.get(parent)?;
            if !row.name.is_empty() && (!caption || self.tree_depth(parent).is_some()) { ancestors.push(row); }
            next = self.parent(parent);
        }
        let mut path = String::new();
        for row in ancestors.into_iter().rev() {
            if !path.is_empty() { path.push_str(" / "); }
            if caption { path.extend(row.caption()); } else { path.push_str(&row.name); }
        }
        Some(path)
    }

    pub fn len(&self) -> usize { self.rows.len() }
    pub fn get(&self, raw: usize) -> Option<&Row> { self.rows.get(raw) }
    pub fn source_clip(&self, raw: usize) -> Option<(SourceAnimationClip, &Row)> {
        let row = self.get(raw).filter(|row| row.kind == Kind::Animation)?;
        let origin = if self.details.draft_clips { SourceAnimationClip::Draft(row.index) } else { SourceAnimationClip::Disk(row.index) };
        Some((origin, row))
    }
    pub fn parent(&self, raw: usize) -> Option<usize> {
        self.parents.get(raw).copied().filter(|&parent| parent != usize::MAX)
    }
    /// 与 GLB 事务使用同一回退名称；沿已有父索引倒序核对，不复制任意祖先路径。
    pub fn node_path_matches(&self, raw: usize, path: &[String]) -> bool {
        let mut remaining = path.len();
        let mut cursor = Some(raw);
        while let Some(current) = cursor {
            let Some(row) = self.get(current) else { return false; };
            if matches!(row.kind, Kind::Node | Kind::Joint) {
                let Some(next) = remaining.checked_sub(1) else { return false; };
                remaining = next;
                let name = self.node_info(row.index).and_then(|info| info.name.as_deref())
                    .filter(|name| !name.is_empty());
                if name.map_or_else(|| path[remaining] != format!("GltfNode{}", row.index),
                    |name| path[remaining] != name) { return false; }
            }
            cursor = self.parent(current);
        }
        remaining == 0
    }
    pub fn subtree_end(&self, raw: usize) -> Option<usize> { self.ends.get(raw).copied() }
    pub fn has_children(&self, raw: usize) -> bool { self.subtree_end(raw).is_some_and(|end| end > raw + 1) }
    pub fn default_collapsed(&self, raw: usize) -> bool {
        self.get(raw).is_some_and(|row| matches!(row.kind, Kind::Resources(_)))
    }
    pub fn node_info(&self, node: usize) -> Option<&NodeInfo> { self.details.nodes.get(node) }
    pub fn is_source_folder(&self, node: usize) -> bool {
        self.node_info(node).is_some_and(|node| node.folder && node.mesh.is_none())
    }
    pub fn node_row(&self, node: usize) -> Option<usize> {
        self.node_rows.get(node).copied().filter(|&raw| raw != usize::MAX)
    }

    /// 先精确证明的旧令牌可由新目录继承；同一目录的所有视图始终得到同一个令牌。
    pub(super) fn node_identity(&self, raw: usize, previous: Option<Arc<()>>) -> Option<Arc<()>> {
        self.get(raw).filter(|row| matches!(row.kind, Kind::Node | Kind::Joint))?;
        let mut identities = self.node_identities.lock().unwrap_or_else(|error| error.into_inner());
        Some(identities.entry(raw).or_insert_with(|| previous.unwrap_or_else(|| Arc::new(()))).clone())
    }
    /// 磁盘与动画会话的片段数可能不同。按稳定资源号和原名复核，不能把旧行号交给新对象。
    pub fn reloaded_row(&self, previous: &Self, raw: Option<usize>, item: Option<ContentItem>) -> Option<usize> {
        let indexed = |index: &Self| {
            let item = item?;
            match item.kind {
                ContentKind::Node => index.node_row(item.id),
                // 草稿可逆序显示。沿用定位文件资源时已按稳定编号排好的行号，不在显示序列上做升序二分。
                ContentKind::Animation if !index.clip_order.is_empty() => {
                    let pos = index.clip_order.binary_search_by_key(&item.id, |&raw| index.rows[raw].index).ok()?;
                    Some(index.clip_order[pos])
                }
                ContentKind::Animation => index.rows[..index.details.clips.len()]
                    .binary_search_by_key(&item.id, |row| row.index).ok(),
                _ => None,
            }
        };
        let raw = raw.filter(|&raw| previous.get(raw).is_some_and(|row| row.content_item() == item))
            .or_else(|| indexed(previous))?;
        let old = previous.get(raw)?;
        // 压缩材质表会复用旧序号。即使名称相同（尤其是未命名材质），也不能把属性编辑转给另一项。
        if old.kind == Kind::Material && self.details.materials.len() < previous.details.materials.len() {
            return None;
        }
        let same = |&next: &usize| self.get(next).is_some_and(|new| new.index == old.index
            && new.kind == old.kind && new.name == old.name && self.owner_node(next) == previous.owner_node(raw));
        // 动画总在文件最前面；几何、材质及图元常常只因新建或删除动作而整体换行。
        let shifted = raw.checked_sub(previous.details.clips.len()).map(|offset| self.details.clips.len() + offset);
        shifted.filter(same).or_else(|| indexed(self).filter(same))
    }
    pub fn owner_node(&self, mut raw: usize) -> Option<usize> {
        // 节点自身、节点的网格/蒙皮，或网格下的图元；每条路径最多向上两次。
        loop {
            match self.get(raw)?.kind {
                Kind::Node | Kind::Joint => return Some(self.rows[raw].index),
                Kind::Mesh(_) | Kind::Skin(_) | Kind::Primitive { .. } => raw = self.parent(raw)?,
                _ => return None,
            }
        }
    }
}

/// 只记录相对文件默认值的改动。主场景、摆放和文件标签各有一份偏好，共用开合规则。
#[derive(Default)]
pub struct Folds {
    /// 批量的文件级偏好适用于尚未载入的目录；只有逐行开合依赖具体版本。
    pub baseline: FoldBaseline,
    toggled: BTreeSet<usize>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum FoldBaseline {
    #[default]
    Default,
    Expanded,
    Collapsed,
}

impl Folds {
    pub fn has_overrides(&self) -> bool { !self.toggled.is_empty() }
    pub fn with_baseline(baseline: FoldBaseline) -> Self { Self { baseline, ..Self::default() } }
}

impl Index {
    pub fn branch_edit(&self, raw: usize, compact: bool, operation: BranchOperation) -> Option<BranchEdit> {
        let root = (raw != usize::MAX).then_some(raw);
        if root.is_some_and(|raw| self.view_depth(raw, compact).is_none() || !self.view_has_children(raw, compact)) {
            return None;
        }
        // 资源分组和网格下面只有叶子，展开与折叠只需修改分组自身。
        let end = root.map_or_else(|| self.len(), |raw| match self.rows[raw].kind {
            Kind::Resources(_) | Kind::Mesh(_) => raw + 1,
            _ => self.ends[raw],
        });
        match operation {
            BranchOperation::ExpandAll => Some(BranchEdit::Expand { start: root.unwrap_or(0), end }),
            BranchOperation::CollapseAll => Some(BranchEdit::Collapse { cursor: root.map_or(0, |raw| raw + 1), end, root }),
            BranchOperation::CollapseOthers => root.map(|keep| BranchEdit::CollapseOther { cursor: 0, keep }),
        }
    }

    pub fn branch_at_baseline(&self, raw: usize, baseline: FoldBaseline) -> Option<bool> {
        self.has_children(raw).then(|| match baseline {
            FoldBaseline::Default => self.default_collapsed(raw),
            FoldBaseline::Expanded => false,
            FoldBaseline::Collapsed => true,
        })
    }

    pub fn branch(&self, raw: usize, folds: Option<&Folds>) -> Option<bool> {
        self.branch_at_baseline(raw, folds.map_or(FoldBaseline::Default, |folds| folds.baseline))
            .map(|collapsed| collapsed ^ folds.is_some_and(|folds| folds.toggled.contains(&raw)))
    }

    pub fn toggle(&self, raw: usize, folds: &mut Folds) -> Option<bool> {
        let previous = self.branch(raw, Some(folds))?;
        if !folds.toggled.remove(&raw) { folds.toggled.insert(raw); }
        Some(!previous)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BranchOperation { ExpandAll, CollapseAll, CollapseOthers }

/// 右键分支操作按已有的行构建预算分帧，折叠全部只访问目标范围中的可用行。
pub enum BranchEdit {
    Expand { start: usize, end: usize },
    Collapse { cursor: usize, end: usize, root: Option<usize> },
    CollapseOther { cursor: usize, keep: usize },
}

impl BranchEdit {
    pub fn advance(&mut self, tree: &mut Tree) -> (bool, bool) {
        self.advance_with(&tree.index.clone(), tree.compact, tree, |tree, range| {
            // 独立树有折叠索引，只访问可能需要展开的行。
            let defaults = tree.default_folds.iter().copied().filter(|raw| range.contains(raw) && tree.is_collapsed(*raw));
            let explicit = tree.folds.toggled.range(range.clone()).next().copied();
            defaults.chain(explicit).min()
        }, |tree, raw, collapsed| tree.is_collapsed(raw) != collapsed && tree.toggle(raw))
    }

    /// 目录区间、祖先保护和分帧预算共用。开合状态由独立标签或具体挂载实例持有。
    pub fn advance_with<T>(&mut self, index: &Index, compact: bool, view: &mut T,
        next_fold: impl Fn(&T, Range<usize>) -> Option<usize>, set: impl Fn(&mut T, usize, bool) -> bool,
    ) -> (bool, bool) {
        let mut changed = false;
        for _ in 0..super::MAX_GLTF_ENTRY_ROWS_PER_FRAME {
            match self {
                Self::Expand { start, end } => {
                    let Some(raw) = next_fold(view, *start..*end) else { return (true, changed); };
                    if index.view_depth(raw, compact).is_some() && index.view_has_children(raw, compact) {
                        changed |= set(view, raw, false);
                    }
                    *start = index.view_next(raw, compact);
                }
                Self::Collapse { cursor, end, root } => {
                    let raw = *cursor;
                    if raw >= *end {
                        // 目标最后折叠，重新打开这一行时，后代的状态已写完。
                        changed |= root.is_some_and(|raw| set(view, raw, true));
                        return (true, changed);
                    }
                    if index.view_depth(raw, compact).is_some() && index.view_has_children(raw, compact) {
                        changed |= set(view, raw, true);
                    }
                    *cursor = index.view_next(raw, compact);
                }
                Self::CollapseOther { cursor, keep } => {
                    let raw = *cursor;
                    let Some(end) = index.subtree_end(raw) else { return (true, changed); };
                    if index.view_depth(raw, compact).is_none() {
                        *cursor = index.view_next(raw, compact);
                        continue;
                    }
                    if raw < *keep && *keep < end {
                        changed |= set(view, raw, false);
                        *cursor += 1;
                    } else {
                        if raw != *keep && index.view_has_children(raw, compact) { changed |= set(view, raw, true); }
                        *cursor = end;
                    }
                }
            }
        }
        (false, changed)
    }
}

/// 独立文件上的可见序号用区间树定位，单次开合不全量重排；场景组合按预算投影同一目录。
pub struct Tree {
    index: Arc<Index>,
    folds: Folds,
    compact: bool,
    size: usize,
    cover: Vec<usize>,
    visible: Vec<[usize; 2]>,
}

impl std::ops::Deref for Tree {
    type Target = Index;
    fn deref(&self) -> &Index { &self.index }
}

impl Tree {
    pub(crate) fn shared_index(&self) -> Arc<Index> { self.index.clone() }

    pub fn new(index: Arc<Index>, cancel: &AtomicBool) -> Result<Self, String> {
        let len = index.len();
        let size = len.max(1).next_power_of_two();
        // 两种显示共用折叠覆盖区间。切换只选另一列计数，不复制整棵目录。
        let mut visible = vec![[0; 2]; size * 2];
        for (slot, row) in visible[size..size + len].iter_mut().zip(&index.rows) {
            active(cancel)?;
            *slot = [1, usize::from(!row.kind.is_tree_detail())];
        }
        for index in (1..size).rev() {
            visible[index] = [visible[index * 2][0] + visible[index * 2 + 1][0],
                visible[index * 2][1] + visible[index * 2 + 1][1]];
        }
        active(cancel)?;
        let mut tree = Self { index: Arc::clone(&index), folds: Folds::default(), compact: false,
            size, cover: vec![0; size * 2], visible };
        // 隐藏区间永远不随用户开合。独立 GLB 保留现有区间树，无需重排/复制原始目录。
        if !index.scenes.is_empty() {
            if index.scene_zero.is_empty() {
                tree.set_hidden(1, 0, size, index.scenes.start, index.scenes.end, true);
            } else {
                tree.set_hidden(1, 0, size, index.scenes.start, index.scene_zero.start + 1, true);
                if index.scene_zero.end < index.scenes.end {
                    tree.set_hidden(1, 0, size, index.scene_zero.end, index.scenes.end, true);
                }
            }
        }
        for &raw in &index.default_folds {
            active(cancel)?;
            if index.has_children(raw) {
                tree.set_hidden(1, 0, tree.size, raw + 1, tree.ends[raw], true);
            }
        }
        Ok(tree)
    }

    pub fn set_compact(&mut self, compact: bool) -> bool {
        std::mem::replace(&mut self.compact, compact) != compact
    }
    pub fn compact(&self) -> bool { self.compact }
    pub fn tree_depth(&self, raw: usize) -> Option<usize> { self.index.view_depth(raw, self.compact) }
    pub fn has_children(&self, raw: usize) -> bool { self.index.view_has_children(raw, self.compact) }
    pub fn visible_len(&self) -> usize { self.visible[1][usize::from(self.compact)] }
    pub fn is_collapsed(&self, index: usize) -> bool {
        self.has_children(index) && self.tree_depth(index).is_some() && self.index.branch(index, Some(&self.folds)) == Some(true)
    }

    pub fn start_branch_edit(&self, raw: usize, operation: BranchOperation) -> Option<BranchEdit> {
        self.index.branch_edit(raw, self.compact, operation)
    }

    pub fn reveal(&mut self, raw: usize) -> Option<usize> {
        self.tree_depth(raw)?;
        let mut parent = self.parent(raw);
        while let Some(next) = parent {
            if self.is_collapsed(next) { self.toggle(next); }
            parent = self.parent(next);
        }
        self.visible_position(raw)
    }

    pub fn visible_position(&self, raw: usize) -> Option<usize> {
        self.tree_depth(raw)?;
        let column = usize::from(self.compact);
        let mut offset = 0;
        let mut node = self.size + raw;
        loop {
            if self.cover[node] > 0 { return None; }
            if node == 1 { return Some(offset); }
            if node % 2 == 1 { offset += self.visible[node - 1][column]; }
            node /= 2;
        }
    }

    pub fn visible_at(&self, mut offset: usize) -> Option<usize> {
        if offset >= self.visible_len() { return None; }
        let column = usize::from(self.compact);
        let mut node = 1;
        while node < self.size {
            let left = node * 2;
            if offset < self.visible[left][column] {
                node = left;
            } else {
                offset -= self.visible[left][column];
                node = left + 1;
            }
        }
        Some(node - self.size)
    }

    pub fn toggle(&mut self, index: usize) -> bool {
        if self.tree_depth(index).is_none() || !self.has_children(index) { return false; }
        let Some(hide) = self.index.toggle(index, &mut self.folds) else { return false };
        self.set_hidden(1, 0, self.size, index + 1, self.ends[index], hide);
        true
    }

    fn set_hidden(&mut self, node: usize, start: usize, end: usize, from: usize, to: usize, hide: bool) {
        if to <= start || end <= from { return; }
        if from <= start && end <= to {
            if hide { self.cover[node] += 1; } else { self.cover[node] -= 1; }
        } else {
            let mid = (start + end) / 2;
            self.set_hidden(node * 2, start, mid, from, to, hide);
            self.set_hidden(node * 2 + 1, mid, end, from, to, hide);
        }
        self.visible[node] = if self.cover[node] > 0 { [0; 2] } else if end - start == 1 {
            self.rows.get(start).map_or([0; 2], |row| [1, usize::from(!row.kind.is_tree_detail())])
        } else {
            [self.visible[node * 2][0] + self.visible[node * 2 + 1][0],
                self.visible[node * 2][1] + self.visible[node * 2 + 1][1]]
        };
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Document {
    animations: Vec<Animation>,
    accessors: Vec<Accessor>,
    scene: Option<usize>,
    scenes: Vec<Scene>,
    nodes: Vec<Node>,
    meshes: Vec<Mesh>,
    skins: Vec<Skin>,
    // 公共依赖枚举需要原条目的扩展和槽名。只留到后台摘要和目录属性提取完成。
    materials: Vec<serde_json::Value>,
    textures: Vec<serde_json::Value>,
    samplers: Vec<serde::de::IgnoredAny>,
    images: Vec<Resource>,
    cameras: Vec<Resource>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Resource {
    name: String,
    #[serde(flatten)]
    detail: properties::ResourceDetail,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Animation {
    name: String,
    channels: Vec<Channel>,
    samplers: Vec<Sampler>,
}

#[derive(Deserialize)]
struct Sampler { input: usize, output: Option<usize> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct Channel { target: ChannelTarget, sampler: Option<usize> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChannelTarget { node: Option<usize> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct Accessor {
    max: Vec<f32>,
    count: Option<u64>,
    #[serde(rename = "type")]
    shape: String,
    #[serde(rename = "componentType")]
    component: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Scene {
    name: String,
    nodes: Vec<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    name: Option<String>,
    children: Vec<usize>,
    mesh: Option<usize>,
    skin: Option<usize>,
    camera: Option<usize>,
    extensions: serde_json::Value,
    extras: serde_json::Value,
    #[serde(flatten)]
    pose: properties::Pose,
}

impl Node {
    fn is_empty_placement_slot(&self) -> bool {
        use feathrise_editor_animation_model::data::GlbStructure;
        self.name.is_none() && self.children.is_empty() && self.mesh.is_none() && self.skin.is_none()
            && self.camera.is_none() && self.extensions.is_null()
            && self.extras.as_object().is_some_and(|fields| fields.len() == 1)
            && self.extras[GlbStructure::EMPTY_PLACEMENT_SLOT].as_bool() == Some(true)
    }

    fn is_scene_metadata(&self) -> bool {
        use feathrise_scene_content::{SCENE_SCHEMA_VERSION, SceneId};
        // 场景协议以 extras 标记默认场景中的根空节点。带内容的对象始终按普通 GLB 节点保留。
        self.children.is_empty() && self.mesh.is_none() && self.skin.is_none() && self.camera.is_none()
            && (self.extensions.is_null() || self.extensions.as_object().is_some_and(|fields| fields.is_empty()))
            && self.extras.get("feathrise_id").is_none()
            && self.extras["feathrise_folder"].as_bool() != Some(true)
            && self.extras["feathrise_scene_version"].as_u64() == Some(u64::from(SCENE_SCHEMA_VERSION))
            && self.extras["feathrise_scene_id"].as_str().is_some_and(|id| SceneId::parse(id).is_ok())
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Mesh {
    name: String,
    primitives: Vec<statistics::Primitive>,
}

impl Mesh {
    fn into_details(self) -> Vec<properties::Primitive> {
        self.primitives.into_iter().map(|item| item.detail).collect()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Skin {
    name: String,
    joints: Vec<usize>,
    skeleton: Option<usize>,
    #[serde(rename = "inverseBindMatrices")]
    inverse_bind: Option<usize>,
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消 GLB 结构读取".into());
    }
    Ok(())
}

pub fn read_json(
    root: &Path,
    relative: &str,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    active(cancel)?;
    read_json_file(&mut open_asset(root, relative)?, cancel)
}

/// 调用方各自校验文件代次，只共用读盘与构建流程。IO 只读取文件前的 JSON，解析留给计算池。
pub async fn load(
    root: PathBuf, relative: String, draft: Option<Arc<AnimationDocument>>, cancel: Arc<AtomicBool>,
) -> Result<Arc<Index>, String> {
    use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool};
    if let Some(draft) = draft.as_ref().filter(|draft| draft.has_structure_draft()).cloned() {
        return AsyncComputeTaskPool::get().spawn(async move {
            from_json(draft.source_structure().json(), Some(&draft), &cancel).map(Arc::new)
        }).await;
    }
    let reading = cancel.clone();
    let bytes = IoTaskPool::get().spawn(async move { read_json(&root, &relative, &reading) }).await?;
    AsyncComputeTaskPool::get().spawn(async move {
        decode_with_draft(&bytes, draft.as_deref(), &cancel).map(Arc::new)
    }).await
}

/// 树和右侧属性使用同一只读路径门，文件符号链接也须留在工程资产根内。
pub fn open_asset(root: &Path, relative: &str) -> Result<File, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = feathrise_editor_assets::files::safe_asset_path(&root, relative)?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("文件不属于当前工程资产目录".into());
    }
    File::open(path).map_err(|error| error.to_string())
}

/// 初读与复核使用同一容器解析。返回时句柄位于 JSON 首字节，后续不能把 BIN 算入目录。
fn json_length(file: &mut File, size: u64) -> Result<u64, String> {
    let mut header = [0; 20];
    let length = if size >= 4 {
        file.read_exact(&mut header[..4]).map_err(|error| error.to_string())?;
        if &header[..4] == b"glTF" {
            file.read_exact(&mut header[4..]).map_err(|error| error.to_string())?;
            let word = |at| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
            let length = u64::from(word(12));
            if word(4) != 2 || u64::from(word(8)) != size || &header[16..] != b"JSON"
                || length == 0 || 20 + length > size {
                return Err("GLB 2.0 文件头或 JSON 块长度无效".into());
            }
            length
        } else {
            // 文本 glTF 的整个文件就是目录。两种容器共用解析、取消和文件版本校验。
            file.rewind().map_err(|error| error.to_string())?;
            size
        }
    } else { size };
    Ok(length)
}

pub fn verify_json_file(file: &mut File, expected: &[u8], cancel: &AtomicBool) -> Result<(), String> {
    use feathrise_editor_assets::files::{CancelRead, reader_matches_bytes};
    active(cancel)?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let length = json_length(file, size)?;
    let reader = CancelRead { inner: file.take(length), cancelled: Some(cancel) };
    if length != expected.len() as u64 || !reader_matches_bytes(reader, expected).map_err(|e| e.to_string())? {
        return Err("模型目录在统计期间发生变化，请刷新目录".into());
    }
    Ok(())
}

pub fn read_json_file(file: &mut File, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    active(cancel)?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    let length = json_length(file, before.len())?;
    let length = usize::try_from(length).map_err(|_| "glTF 目录超过当前平台可寻址范围")?;
    // GLB 只读取 JSON，独立网格、贴图和动画二进制仍由原资源加载器持有。
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|error| format!("无法分配 GLB 目录读取缓冲：{error}"))?;
    bytes.resize(length, 0);
    for chunk in bytes.chunks_mut(64 * 1024) {
        active(cancel)?;
        file.read_exact(chunk).map_err(|error| error.to_string())?;
    }
    let after = file.metadata().map_err(|error| error.to_string())?;
    if after.len() != before.len() || after.modified().ok() != before.modified().ok() {
        return Err("GLB 已改变，等待预览重新加载".into());
    }
    Ok(bytes)
}

struct Build<'a> {
    document: Document,
    rows: Vec<Row>,
    parented: Vec<bool>,
    joints: Vec<bool>,
    visited: Vec<usize>,
    meshes: Vec<bool>,
    skins: Vec<bool>,
    cancel: &'a AtomicBool,
}

impl Build<'_> {
    fn scene_metadata_node(&self) -> Result<Option<usize>, String> {
        let Some(scene) = self.document.scenes.get(self.document.scene.unwrap_or_default()) else { return Ok(None); };
        let mut marker = None;
        for &raw in &scene.nodes {
            active(self.cancel)?;
            if self.document.nodes.get(raw).is_some_and(Node::is_scene_metadata)
                && self.joints.get(raw) == Some(&false)
                && marker.replace(raw).is_some()
            { return Ok(None); } // 不明确的标记保留在树中，交给源文件检查。
        }
        Ok(marker)
    }

    fn push(
        rows: &mut Vec<Row>,
        kind: Kind,
        index: usize,
        name: &str,
        depth: usize,
    ) {
        // 保留原名参与骨骼映射与选区身份；单行显示的处理只在可见行生成标签时进行。
        rows.push(Row {
            kind,
            index,
            name: name.to_owned(),
            depth,
        });
    }

    fn mesh(rows: &mut Vec<Row>, mesh: usize, item: &Mesh, depth: usize, cancel: &AtomicBool) -> Result<(), String> {
        Self::push(rows, Kind::Mesh(item.primitives.len()), mesh, &item.name, depth);
        for primitive in 0..item.primitives.len() {
            active(cancel)?;
            Self::push(rows, Kind::Primitive { mesh }, primitive, "", depth + 1);
        }
        Ok(())
    }

    fn walk(&mut self, roots: Vec<usize>, depth: usize, epoch: usize) -> Result<(), String> {
        let mut pending: Vec<_> = roots
            .into_iter()
            .rev()
            .map(|index| (index, depth))
            .collect();
        while let Some((index, depth)) = pending.pop() {
            active(self.cancel)?;
            let node = self
                .document
                .nodes
                .get(index)
                .ok_or("GLB 场景引用了无效节点")?;
            if self.visited[index] == epoch {
                return Err("GLB 场景包含循环或重复的节点引用".into());
            }
            self.visited[index] = epoch;
            let kind = if self.joints[index] {
                Kind::Joint
            } else {
                Kind::Node
            };
            Self::push(&mut self.rows, kind, index, node.name.as_deref().unwrap_or_default(), depth);
            if let Some(mesh) = node.mesh {
                let item = self
                    .document
                    .meshes
                    .get(mesh)
                    .ok_or("GLB 节点引用了无效网格")?;
                Self::mesh(&mut self.rows, mesh, item, depth + 1, self.cancel)?;
                self.meshes[mesh] = true;
            }
            if let Some(skin) = node.skin {
                let item = self
                    .document
                    .skins
                    .get(skin)
                    .ok_or("GLB 节点引用了无效蒙皮")?;
                Self::push(
                    &mut self.rows,
                    Kind::Skin(item.joints.len()),
                    skin,
                    &item.name,
                    depth + 1,
                );
                self.skins[skin] = true;
            }
            pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
        }
        Ok(())
    }

    fn finish(mut self, draft: Option<&AnimationDocument>) -> Result<Index, String> {
        for (index, node) in self.document.nodes.iter().enumerate() {
            active(self.cancel)?;
            for &child in &node.children {
                let flag = self
                    .parented
                    .get_mut(child)
                    .ok_or("GLB 包含无效子节点引用")?;
                if child == index || std::mem::replace(flag, true) {
                    return Err("GLB 节点的父级关系无效".into());
                }
            }
        }
        for skin in &self.document.skins {
            active(self.cancel)?;
            for &joint in &skin.joints {
                *self.joints.get_mut(joint).ok_or("GLB 蒙皮引用了无效关节")? = true;
            }
        }
        // 动画为文件直属行，维持 GLB 原顺序与下标，和普通场景根下的片段次序相同。
        let mut clips = Vec::new();
        if let Some(draft) = draft {
            for clip in &draft.clips {
                active(self.cancel)?;
                Self::push(&mut self.rows, Kind::Animation, clip.source_index, &clip.name, 0);
                let targets = clip.channels.iter().map(|channel| channel.node).collect::<HashSet<_>>().len();
                clips.push((clip.channels.len(), targets, Some(draft.clip_duration(clip))));
            }
        } else {
            for (index, animation) in self.document.animations.iter().enumerate() {
                active(self.cancel)?;
                Self::push(&mut self.rows, Kind::Animation, index, &animation.name, 0);
                // 只在后台遍历采样器。缺少时间上界时保留未知，不从帧率猜片段时长。
                let duration = animation.samplers.iter().try_fold(0.0_f32, |max, sampler|
                    self.document.accessors.get(sampler.input)?.max.first().copied()
                        .filter(|value| value.is_finite()).map(|value| max.max(value)));
                let targets = animation.channels.iter().filter_map(|channel| channel.target.node).collect::<HashSet<_>>().len();
                clips.push((animation.channels.len(), targets, duration.filter(|_| !animation.samplers.is_empty())));
            }
        }
        let scene_metadata_node = self.scene_metadata_node()?;
        let scene_count = self.document.scenes.len();
        for index in 0..scene_count {
            active(self.cancel)?;
            let scene = &mut self.document.scenes[index];
            Self::push(&mut self.rows, Kind::Scene, index, &scene.name, 0);
            let roots = std::mem::take(&mut scene.nodes);
            self.walk(roots, 1, index + 1)?;
        }
        let loose: Vec<_> = self
            .parented
            .iter()
            .enumerate()
            .filter_map(|(index, &parented)| {
                if parented || self.visited[index] != 0 { return None; }
                if self.document.nodes[index].is_empty_placement_slot() {
                    self.visited[index] = scene_count + 1;
                    return None;
                }
                Some(index)
            })
            .collect();
        if !loose.is_empty() {
            Self::push(&mut self.rows, Kind::LooseNodes, 0, "", 0);
            self.walk(loose, 1, scene_count + 1)?;
        }
        if self.visited.contains(&0) {
            return Err("GLB 包含无法从父级访问的节点".into());
        }
        if self.meshes.contains(&false) || self.skins.contains(&false) {
            Self::push(&mut self.rows, Kind::LooseAssets, 0, "", 0);
            for (index, item) in self.document.meshes.iter().enumerate() {
                active(self.cancel)?;
                if !self.meshes[index] {
                    Self::mesh(&mut self.rows, index, item, 1, self.cancel)?;
                }
            }
            for (index, item) in self.document.skins.iter().enumerate() {
                active(self.cancel)?;
                if !self.skins[index] {
                    Self::push(
                        &mut self.rows,
                        Kind::Skin(item.joints.len()),
                        index,
                        &item.name,
                        1,
                    );
                }
            }
        }
        let resources = |entries: Vec<serde_json::Value>| -> Result<Vec<Resource>, String> {
            entries.into_iter().map(|item| {
                active(self.cancel)?;
                Resource::deserialize(item).map_err(|error| format!("GLB 资源属性无效：{error}"))
            }).collect()
        };
        let materials = resources(self.document.materials)?;
        let textures = resources(self.document.textures)?;
        for (kind, item_kind, items) in [
            (ContentKind::Material, Kind::Material, &materials),
            (ContentKind::Texture, Kind::Texture, &textures),
            (ContentKind::Image, Kind::Image, &self.document.images),
            (ContentKind::Camera, Kind::Camera, &self.document.cameras),
        ] {
            if items.is_empty() { continue; }
            Self::push(&mut self.rows, Kind::Resources(kind), 0, "", 0);
            for (index, item) in items.iter().enumerate() {
                active(self.cancel)?;
                Self::push(&mut self.rows, item_kind, index, &item.name, 1);
            }
        }
        let mut index = Index::new(self.rows, self.cancel)?;
        index.scene_metadata_node = scene_metadata_node;
        index.default_scene = self.document.scene.unwrap_or(0);
        // 名称和层级已经在目录里，属性快照只保留单击需要的元数据，不保留源 JSON、模型或图像。
        index.details = properties::Details {
            clips, draft_clips: draft.is_some(),
            nodes: self.document.nodes.into_iter().map(|node| NodeInfo {
                name: node.name, mesh: node.mesh, skin: node.skin, pose: node.pose,
                placement_id: node.extras.get("feathrise_id").and_then(serde_json::Value::as_str).map(str::to_owned),
                folder: node.extras.get("feathrise_folder").and_then(serde_json::Value::as_bool) == Some(true),
            }).collect(),
            primitives: self.document.meshes.into_iter().map(Mesh::into_details).collect(),
            materials: materials.into_iter().map(|resource| resource.detail).collect(),
            textures: textures.into_iter().map(|resource| resource.detail).collect(),
            images: self.document.images.into_iter().map(|resource| resource.detail).collect(),
            cameras: self.document.cameras.into_iter().map(|resource| resource.detail).collect(),
        };
        Ok(index)
    }
}

pub fn decode(bytes: &[u8], cancel: &AtomicBool) -> Result<Index, String> {
    decode_with_draft(bytes, None, cancel)
}

/// 显式编辑会话的未保存片段使用稳定 source_index，文件中的几何和其余内容仍按 glTF 原下标。
pub fn decode_with_draft(bytes: &[u8], draft: Option<&AnimationDocument>, cancel: &AtomicBool) -> Result<Index, String> {
    let document = statistics::parse_directory(bytes, cancel)?;
    // 动作草稿会改变行数。先对原文件计数，再叠加工作台行。异常统计不能阻止浏览可用的树。
    let summary = DiskSummary::new(bytes, &document, cancel)?;
    let mut index = build_index(document, draft, cancel)?;
    index.disk_summary = Some(Arc::new(summary));
    Ok(index)
}

/// 网格草稿已经解析了 JSON。借用当前结构反序列化目录，沿用与磁盘相同的索引构建器。
pub fn from_json(value: &serde_json::Value, draft: Option<&AnimationDocument>, cancel: &AtomicBool)
    -> Result<Index, String> {
    active(cancel)?;
    let document = Document::deserialize(value).map_err(|error| format!("GLB 结构解析失败：{error}"))?;
    build_index(document, draft, cancel)
}

fn build_index(document: Document, draft: Option<&AnimationDocument>, cancel: &AtomicBool) -> Result<Index, String> {
    let nodes = document.nodes.len();
    Build {
        rows: Vec::new(),
        parented: vec![false; nodes],
        joints: vec![false; nodes],
        visited: vec![0; nodes],
        meshes: vec![false; document.meshes.len()],
        skins: vec![false; document.skins.len()],
        document,
        cancel,
    }
    .finish(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_rows_resolve_file_indices_without_matching_display_names() {
        let cancel = AtomicBool::new(false);
        let index = from_json(&serde_json::json!({
            "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0,"skin":0}],
            "meshes":[{"primitives":[{}]}], "skins":[{"joints":[0]}],
            "materials":[{"name":"同名"},{"name":"同名"}], "textures":[{"source":0}],
            "images":[{"uri":"missing.png"}]
        }), None, &cancel).unwrap();
        let row = |kind, index_in_file| index.resource_row(GlbResourceId { kind, index: index_in_file });
        assert_eq!(row("nodes", 0), index.node_row(0));
        assert_eq!(row("meshes", 0), index.mesh_row(0));
        for (kind, id) in [("materials",1), ("textures",0), ("images",0), ("skins",0)] {
            let raw = row(kind, id).unwrap();
            assert_eq!(index.get(raw).unwrap().index, id);
            assert_eq!(index.get(raw).unwrap().content_item().unwrap().kind.key(), kind);
        }
        assert!(row("materials", 2).is_none());
        assert!(row("textures", usize::MAX).is_none());
        assert!(row("bufferViews", 0).is_none());
        // 作者删除过片段并重排显示后，文件序号 0 对应稳定 ID 3，行号 0 对应稳定 ID 9。
        let clips = [9, 3].into_iter().map(|index| Row {
            kind: Kind::Animation, index, name: "同名".into(), depth: 0,
        }).collect();
        let index = Index::new(clips, &cancel).unwrap();
        assert_eq!(index.resource_row(GlbResourceId { kind: "animations", index: 0 }), Some(1));
        assert_eq!(index.resource_row(GlbResourceId { kind: "animations", index: 1 }), Some(0));
    }

    #[test]
    fn branch_edits_preserve_the_target_subtree_and_its_ancestors() {
        let rows = [0, 1, 2, 1, 2, 0, 1].into_iter().enumerate()
            .map(|(index, depth)| Row { kind: Kind::Node, index, depth, name: String::new() }).collect();
        let cancel = AtomicBool::new(false);
        let mut tree = Tree::new(Arc::new(Index::new(rows, &cancel).unwrap()), &cancel).unwrap();
        tree.toggle(0);
        tree.toggle(1);
        let mut isolate = tree.start_branch_edit(3, BranchOperation::CollapseOthers).unwrap();
        assert_eq!(isolate.advance(&mut tree), (true, true));
        assert_eq!((0..tree.visible_len()).filter_map(|index| tree.visible_at(index)).collect::<Vec<_>>(), [0, 1, 3, 4, 5]);

        let mut expand = tree.start_branch_edit(0, BranchOperation::ExpandAll).unwrap();
        assert_eq!(expand.advance(&mut tree), (true, true));
        assert_eq!((0..tree.visible_len()).filter_map(|index| tree.visible_at(index)).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
        assert!(tree.is_collapsed(5), "展开只改变目标分支和其后代");
    }

    #[test]
    fn collapse_all_retains_siblings_and_keeps_descendants_closed_after_reopening() {
        let rows = [0, 1, 2, 1, 2, 0, 1].into_iter().enumerate()
            .map(|(index, depth)| Row { kind: Kind::Node, index, depth, name: String::new() }).collect();
        let cancel = AtomicBool::new(false);
        let mut tree = Tree::new(Arc::new(Index::new(rows, &cancel).unwrap()), &cancel).unwrap();
        assert_eq!(tree.start_branch_edit(0, BranchOperation::CollapseAll).unwrap().advance(&mut tree), (true, true));
        let visible = |tree: &Tree| (0..tree.visible_len()).filter_map(|i| tree.visible_at(i)).collect::<Vec<_>>();
        assert_eq!(visible(&tree), [0, 5, 6]);
        assert!(tree.toggle(0));
        assert_eq!(visible(&tree), [0, 1, 3, 5, 6]);
        assert!(tree.is_collapsed(1) && tree.is_collapsed(3));

        // 独立 GLB 文件根不占源文件的行号；它的命令仍重置每个直属分支。
        assert_eq!(tree.start_branch_edit(usize::MAX, BranchOperation::CollapseAll).unwrap().advance(&mut tree), (true, true));
        assert_eq!(visible(&tree), [0, 5]);
        assert!(tree.start_branch_edit(usize::MAX, BranchOperation::CollapseOthers).is_none());
    }

    #[test]
    fn viewport_selects_the_scene_zero_instance_of_a_shared_mesh() {
        let cancel = AtomicBool::new(false);
        let rows = decode(br#"{
            "scenes":[{"nodes":[0,1]},{"nodes":[2]}],
            "nodes":[{"mesh":0},{"mesh":0},{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
        }"#, &cancel).unwrap();
        let tree = Tree::new(Arc::new(rows), &cancel).unwrap();
        assert_eq!(tree.scene_mesh_row(0), Some(2));
        assert_eq!(tree.scene_mesh_row(1), Some(5));
        assert_eq!(tree.scene_mesh_row(2), None);
        assert_eq!(tree.mesh_row(0), Some(2)); // 独立图元没有所属节点，定位到首个对应网格。
    }

    #[test]
    fn scene_index_default_scene_selects_first_occurrence_of_shared_mesh() {
        let mut index = decode(br#"{
            "scene":1,"scenes":[{"nodes":[0]},{"nodes":[1,2]}],
            "nodes":[{"mesh":0},{"mesh":0},{"mesh":0}],
            "meshes":[{"primitives":[{}]}]
        }"#, &AtomicBool::new(false)).unwrap();
        index.use_default_scene().unwrap();
        let first = index.scene_mesh_row(1).unwrap();
        assert_ne!(index.scene_mesh_row(2), Some(first));
        assert_eq!(index.mesh_row(0), Some(first));
    }

    #[test]
    fn nested_folds_preserve_child_state_and_visible_order() {
        let cancel = AtomicBool::new(false);
        let rows = decode(br#"{
            "scenes":[{"nodes":[0,3]}],
            "nodes":[{"children":[1]},{"children":[2]},{},{}]
        }"#, &cancel).unwrap();
        let mut tree = Tree::new(Arc::new(rows), &cancel).unwrap();
        let visible = |tree: &Tree| (0..tree.visible_len()).map(|index| tree.visible_at(index).unwrap()).collect::<Vec<_>>();
        assert_eq!(visible(&tree), [1, 2, 3, 4]);
        assert!(tree.toggle(2));
        assert_eq!(visible(&tree), [1, 2, 4]);
        assert!(tree.toggle(1));
        assert_eq!(visible(&tree), [1, 4]);
        assert!(tree.toggle(1));
        assert_eq!(visible(&tree), [1, 2, 4]);
        assert!(tree.toggle(2));
        assert_eq!(visible(&tree), [1, 2, 3, 4]);
        assert!(!tree.toggle(3));
        assert_eq!(tree.visible_at(5), None);
    }

    #[test]
    fn single_scene_tree_keeps_raw_indices_and_hides_other_scenes() {
        let cancel = AtomicBool::new(false);
        let index = decode(br#"{
            "scene":1,"scenes":[{"name":"Main","nodes":[0]},{"name":"Other","nodes":[2]}],
            "nodes":[{"name":"Root","children":[1]},{"name":"Child"},{"name":"OtherRoot"},{"name":"Loose"}],
            "animations":[{"name":"Walk"}],"materials":[{"name":"Unused"}]
        }"#, &cancel).unwrap();
        let mut tree = Tree::new(Arc::new(index), &cancel).unwrap();
        let shown = (0..tree.visible_len()).map(|i| tree.visible_at(i).unwrap()).collect::<Vec<_>>();
        assert_eq!(shown, [0, 2, 3, 6, 7, 8]);
        assert_eq!(tree.tree_depth(2), Some(0));
        assert_eq!(tree.tree_depth(3), Some(1));
        assert_eq!(tree.search_path(3).as_deref(), Some("Root"));
        assert_eq!(tree.full_path(3).as_deref(), Some("Main / Root"));
        assert_eq!(tree.view_next(4, tree.compact()), 6);
        assert_eq!(tree.reveal(5), None);
        assert_eq!(tree.get(5).unwrap().name, "OtherRoot");
        assert!(tree.toggle(2));
        assert_eq!(tree.reveal(3), Some(2));
    }

    #[test]
    fn compact_tree_keeps_objects_and_restores_hidden_folds() {
        let cancel = AtomicBool::new(false);
        let index = Arc::new(decode(br#"{
            "scenes":[{"nodes":[0,2]},{"nodes":[3]}],
            "nodes":[{"name":"Owner","children":[1],"mesh":0,"skin":0},{"name":"Joint"},
                {"name":"Leaf","mesh":0},{"name":"OtherScene"},{"name":"LooseNode"}],
            "meshes":[{"primitives":[{},{}]},{"primitives":[{}]}],"skins":[{"joints":[1]}],
            "animations":[{"name":"Walk"}],"materials":[{}],"textures":[{}],"cameras":[{}],"images":[{}]
        }"#, &cancel).unwrap());
        let owner = index.node_row(0).unwrap();
        let joint = index.node_row(1).unwrap();
        let leaf = index.node_row(2).unwrap();
        let loose = index.node_row(4).unwrap();
        let mesh = index.scene_mesh_row(0).unwrap();
        let primitive = mesh + 1;
        let materials = index.rows.iter().position(|row| row.kind == Kind::Resources(ContentKind::Material)).unwrap();
        let shown = |tree: &Tree| (0..tree.visible_len()).map(|i| tree.visible_at(i).unwrap()).collect::<Vec<_>>();
        let mut tree = Tree::new(Arc::clone(&index), &cancel).unwrap();
        assert!(tree.toggle(mesh));
        assert!(tree.toggle(materials));
        let full = shown(&tree);

        assert!(tree.set_compact(true));
        let compact = shown(&tree);
        assert!(compact.iter().all(|&raw| !index.rows[raw].kind.is_tree_detail()));
        assert_eq!(compact, [0, owner, joint, leaf, index.parent(loose).unwrap(), loose]);
        assert!(tree.has_children(owner));
        assert!(!tree.has_children(leaf));
        assert_eq!(index.view_target(primitive, true), Some(owner));
        assert_eq!(index.view_target(materials, true), None);
        assert_eq!(tree.visible_position(joint), Some(2));
        assert_eq!(tree.visible_position(primitive), None);
        assert!(tree.toggle(owner));
        assert_eq!(tree.visible_position(joint), None);
        assert!(tree.toggle(owner));

        assert!(tree.set_compact(false));
        assert_eq!(shown(&tree), full);
        assert!(tree.visible_position(mesh).is_some());
        assert!(tree.visible_position(primitive).is_none());
        assert!(tree.visible_position(materials + 1).is_some());
    }

    #[test]
    fn shows_real_scene_nodes_meshes_and_unattached_skin() {
        let index = decode(
            br#"{
            "scenes":[{"name":"Main","nodes":[1]}],
            "nodes":[{"name":"Joint"}, {"name":"Root","children":[0],"mesh":0}],
            "meshes":[{"name":"Body","primitives":[{"attributes":{"POSITION":0}}]}],
            "skins":[{"joints":[0]}]
        }"#,
            &AtomicBool::new(false),
        )
        .unwrap();
        let rows = &index.rows;
        assert_eq!(rows.len(), 7);
        assert_eq!(
            rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 1, 2, 3, 2, 0, 1]
        );
        assert!(matches!(rows[0].kind, Kind::Scene));
        assert_eq!(rows[0].name, "Main");
        assert_eq!(rows[1].name, "Root");
        assert!(matches!(rows[2].kind, Kind::Mesh(1)));
        assert!(matches!(rows[3].kind, Kind::Primitive { mesh: 0 }));
        assert_eq!(index.owner_node(3), Some(1));
        assert!(matches!(rows[4].kind, Kind::Joint));
        assert!(matches!(rows[6].kind, Kind::Skin(1)));
        for (row, expected) in [(1, "tree_object"), (2, "tree_mesh"), (3, "tree_primitive"), (4, "tree_joint"), (6, "tree_skin")] {
            assert_eq!(index.row_icon(&rows[row], false), format!("icons/editor/{expected}.png"));
        }
    }

    #[test]
    fn only_authored_tree_folders_change_type_icons_when_expanded() {
        let index = decode(br#"{
            "scenes":[{"nodes":[0]}],
            "nodes":[{"children":[1],"extras":{"feathrise_folder":true}}, {}, {}],
            "meshes":[{"primitives":[{}]}],
            "materials":[{}],"textures":[{}],"images":[{}],"cameras":[{}]
        }"#, &AtomicBool::new(false)).unwrap();
        let folder = index.node_row(0).and_then(|raw| index.get(raw)).unwrap();
        assert_eq!(index.row_icon(folder, false), "icons/editor/tree_folder.png");
        assert_eq!(index.row_icon(folder, true), "icons/editor/tree_root.png");
        let node = index.node_row(1).and_then(|raw| index.get(raw)).unwrap();
        assert_eq!(index.row_icon(node, true), "icons/editor/tree_object.png");
        for (kind, expected) in [
            (Kind::LooseNodes, "tree_loose_nodes"),
            (Kind::LooseAssets, "tree_loose_assets"),
            (Kind::Resources(ContentKind::Material), "tree_material"),
            (Kind::Resources(ContentKind::Texture), "tree_texture"),
            (Kind::Resources(ContentKind::Image), "tree_image"),
            (Kind::Resources(ContentKind::Camera), "tree_camera"),
        ] {
            let row = index.rows.iter().find(|row| row.kind == kind).unwrap();
            let expected = format!("icons/editor/{expected}.png");
            assert_eq!(index.row_icon(row, false), expected);
            assert_eq!(index.row_icon(row, true), expected);
        }
    }

    #[test]
    fn source_tool_routes_dynamic_meshes_and_requires_unambiguous_morph_primitives() {
        let index = decode(br#"{
            "scenes":[{"nodes":[0,1,2,3]}],
            "nodes":[{"mesh":0},{"mesh":0,"skin":0},{"mesh":1},{"mesh":2},{}],
            "skins":[{"joints":[4]}],
            "meshes":[{"primitives":[{}]},{"primitives":[{"targets":[{"POSITION":1}]}]},
                {"primitives":[{"mode":1},{}]}]
        }"#, &AtomicBool::new(false)).unwrap();
        assert!(!index.needs_source_model(0));
        assert!(index.needs_source_model(1));
        assert!(index.needs_source_model(2));
        let raw = index.morph_row(1, None).unwrap();
        assert_eq!(index.owner_node(raw), Some(1), "不能把共用网格号当成目标节点号");
        assert_eq!(index.morph_row(3, None), None);
        assert_eq!(index.morph_row(3, Some(0)), None);
        assert_eq!(index.get(index.morph_row(3, Some(1)).unwrap()).unwrap().index, 1);
        assert_eq!(index.morph_row(3, Some(2)), None);
    }

    #[test]
    fn shape_key_picking_requires_triangle_list_primitives() {
        let index = decode(br#"{
            "meshes":[{"primitives":[{}, {"mode":4}, {"mode":1}, {"mode":5}]}]
        }"#, &AtomicBool::new(false)).unwrap();
        assert!(index.is_triangle_list(0, 0));
        assert!(index.is_triangle_list(0, 1));
        assert!(!index.is_triangle_list(0, 2));
        assert!(!index.is_triangle_list(0, 3));
        assert!(!index.is_triangle_list(0, 4));
    }

    #[test]
    fn both_instances_use_source_indices_and_have_independent_folds() {
        let cancel = AtomicBool::new(false);
        let index = Arc::new(decode(br#"{
            "animations":[{"name":"turn","channels":[{"target":{"node":0}},{"target":{"node":0}}],"samplers":[{"input":0}]},{"name":"turn"}],
            "accessors":[{"max":[0.067]}],
            "scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"extras":{"feathrise_id":"lift","feathrise_folder":true}}],
            "meshes":[{"primitives":[{"material":0},{}]}],"materials":[{"name":"silk","doubleSided":true}],
            "textures":[{"source":0}],"images":[{"mimeType":"image/png","bufferView":4}],"cameras":[{"type":"perspective"}]
        }"#, &cancel).unwrap());
        assert!(matches!(index.get(0).unwrap().kind, Kind::Animation));
        assert_eq!(index.get(1).unwrap().content_item(), Some(ContentItem { kind: ContentKind::Animation, id: 1 }));
        assert_eq!(index.parent(1), None);
        assert_eq!(index.parent(5), Some(4));
        let clip = index.properties(0).unwrap();
        assert!(clip.fields.contains(&("时长", "0.067 秒".into())));
        assert!(clip.fields.contains(&("通道", "2 条".into())));
        assert!(clip.fields.contains(&("目标节点", "1 个".into())));
        assert!(index.properties(5).unwrap().fields.contains(&("材质", "Material0".into())));
        assert!(index.properties(6).unwrap().fields.contains(&("材质", "默认材质".into())));
        for (raw, kind) in [(8, ContentKind::Material), (10, ContentKind::Texture), (12, ContentKind::Image), (14, ContentKind::Camera)] {
            assert_eq!(index.get(raw).unwrap().content_item(), Some(ContentItem { kind, id: 0 }));
            assert!(index.default_collapsed(index.parent(raw).unwrap()));
        }
        let node = index.node_info(0).unwrap();
        assert!(node.name.is_none() && node.folder && node.placement_id.as_deref() == Some("lift"));
        let mut model = Tree::new(index.clone(), &cancel).unwrap();
        let reference = Tree::new(index, &cancel).unwrap();
        assert!(model.toggle(7));
        assert_eq!(model.visible_len(), reference.visible_len() + 1);
        assert!(!model.is_collapsed(7) && reference.is_collapsed(7));
    }

    #[test]
    fn disk_to_draft_preserves_the_same_clip_and_resource_after_a_previous_clip_is_deleted() {
        let cancel = AtomicBool::new(false);
        let bytes = br#"{"animations":[{"name":"turn"},{"name":"turn"}],"materials":[{"name":"silk"}]}"#;
        let disk = decode(bytes, &cancel).unwrap();
        let mut document = feathrise_editor_animation_model::data::tests::test_document();
        document.clips.truncate(1);
        document.clips[0].source_index = 1;
        document.clips[0].name = "turn".into();
        let draft = decode_with_draft(bytes, Some(&document), &cancel).unwrap();
        let clip = |id| Some(ContentItem { kind: ContentKind::Animation, id });
        assert_eq!(draft.reloaded_row(&disk, Some(0), clip(0)), None);
        assert_eq!(draft.reloaded_row(&disk, None, clip(1)), Some(0));
        let material = Some(ContentItem { kind: ContentKind::Material, id: 0 });
        assert_eq!(draft.reloaded_row(&disk, Some(3), material), Some(2));
    }

    #[test]
    fn reloading_a_reversed_draft_finds_same_named_clips_by_stable_id() {
        let cancel = AtomicBool::new(false);
        let mut document = feathrise_editor_animation_model::data::tests::test_document();
        let clip = document.clips[0].clone();
        document.clips = vec![clip.clone(), clip];
        document.clips[0].source_index = 3;
        document.clips[1].source_index = 9;
        let before = decode_with_draft(b"{}", Some(&document), &cancel).unwrap();
        document.clips.reverse();
        let after = decode_with_draft(b"{}", Some(&document), &cancel).unwrap();
        let item = Some(ContentItem { kind: ContentKind::Animation, id: 9 });
        assert_eq!(after.reloaded_row(&before, Some(1), item), Some(0));
        assert_eq!(before.reloaded_row(&after, None, item), Some(1));
    }

    #[test]
    fn material_cleanup_cannot_retarget_selection_to_the_next_unnamed_material() {
        let cancel = AtomicBool::new(false);
        let before = decode(br#"{"materials":[{},{}]}"#, &cancel).unwrap();
        let after = decode(br#"{"materials":[{}]}"#, &cancel).unwrap();
        let raw = before.rows.iter().position(|row| row.kind == Kind::Material);
        let item = Some(ContentItem { kind: ContentKind::Material, id: 0 });
        assert_eq!(before.reloaded_row(&before, raw, item), Some(raw.unwrap()));
        assert_eq!(after.reloaded_row(&before, raw, item), None);
    }

    #[test]
    fn rejects_bad_indices_and_cycles_and_honors_cancellation() {
        for bytes in [
            br#"{"scenes":[{"nodes":[1]}],"nodes":[{}]}"#.as_slice(),
            br#"{"nodes":[{"children":[1]},{"children":[0]}]}"#.as_slice(),
        ] {
            assert!(decode(bytes, &AtomicBool::new(false)).is_err());
        }
        assert!(decode(b"{}", &AtomicBool::new(true)).is_err());
    }
}
