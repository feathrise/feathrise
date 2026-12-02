//! 在后台只读 GLB 首个 JSON 块，展开真实场景、节点和蒙皮关系。

use serde::{Deserialize, de::IgnoredAny};
use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

pub(in super::super) const MAX_JSON: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 65_536;
const MAX_DEPTH: usize = 128;
const CAPTION_CHARS: usize = 192;

#[derive(Clone, Default)]
pub(super) struct Name(Option<Arc<NameText>>);

struct NameText {
    source: String,
    caption_end: usize,
    lowercase: Option<String>,
}

impl Name {
    pub(super) fn new(mut source: String) -> Self {
        source.retain(|character| !character.is_control());
        if source.is_empty() { return Self::default(); }
        let caption_end = source.char_indices().nth(CAPTION_CHARS).map_or(source.len(), |(end, _)| end);
        // 真实名称只保存一份。行标题保留原有排版预算，多场景引用共享完整名称和查找文本。
        let lowercase = (caption_end < source.len()).then(|| source.to_lowercase())
            .filter(|lowercase| lowercase != &source);
        Self(Some(Arc::new(NameText { source, caption_end, lowercase })))
    }

    pub(super) fn source(&self) -> &str { self.0.as_ref().map_or("", |name| &name.source) }

    pub(super) fn caption(&self) -> &str {
        self.0.as_ref().map_or("", |name| &name.source[..name.caption_end])
    }

    pub(super) fn extended_search(&self) -> Option<&str> {
        let name = self.0.as_ref()?;
        (name.caption_end < name.source.len()).then_some(name.lowercase.as_deref().unwrap_or(&name.source))
    }
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Scene,
    Node,
    Joint,
    Mesh(usize),
    Skin(usize),
    LooseNodes,
    LooseAssets,
}

pub(super) struct Row {
    pub kind: Kind,
    pub index: usize,
    pub name: Name,
    pub depth: usize,
}

/// 展开状态只更新受影响的区间，虚拟行按可见序号定位，不在交互帧遍历整个 GLB。
pub(super) struct Tree {
    rows: Vec<Row>,
    parents: Vec<Option<usize>>,
    ends: Vec<usize>,
    scene_mesh_rows: HashMap<usize, usize>,
    mesh_rows: HashMap<usize, usize>,
    collapsed: BTreeSet<usize>,
    size: usize,
    cover: Vec<usize>,
    visible: Vec<usize>,
}

impl Tree {
    pub(super) fn new(rows: Vec<Row>, cancel: &AtomicBool) -> Result<Self, String> {
        let mut ends = vec![rows.len(); rows.len()];
        let mut parents = Vec::with_capacity(rows.len());
        let mut ancestors: Vec<usize> = Vec::new();
        let mut scene_mesh_rows = HashMap::new();
        let mut mesh_rows = HashMap::new();
        let mut scene_zero = false;
        for (index, row) in rows.iter().enumerate() {
            active(cancel)?;
            while ancestors.last().is_some_and(|&parent| rows[parent].depth >= row.depth) {
                ends[ancestors.pop().unwrap()] = index;
            }
            let parent = ancestors.last().copied();
            parents.push(parent);
            if row.depth == 0 {
                scene_zero = matches!(row.kind, Kind::Scene) && row.index == 0;
            }
            if matches!(row.kind, Kind::Mesh(_)) {
                mesh_rows.entry(row.index).or_insert(index);
                if scene_zero && let Some(node) = parent.map(|parent| &rows[parent])
                    && matches!(node.kind, Kind::Node | Kind::Joint)
                {
                    // 同一个网格可以被不同节点实例引用，Scene0 点击按实际父节点分别定位。
                    scene_mesh_rows.insert(node.index, index);
                }
            }
            ancestors.push(index);
        }
        let size = rows.len().max(1).next_power_of_two();
        let mut visible = vec![0; size * 2];
        visible[size..size + rows.len()].fill(1);
        for index in (1..size).rev() {
            visible[index] = visible[index * 2] + visible[index * 2 + 1];
        }
        active(cancel)?;
        Ok(Self { rows, parents, ends, scene_mesh_rows, mesh_rows,
            collapsed: BTreeSet::new(), size, cover: vec![0; size * 2], visible })
    }

    pub(super) fn is_empty(&self) -> bool { self.rows.is_empty() }
    pub(super) fn get(&self, index: usize) -> Option<&Row> { self.rows.get(index) }
    pub(super) fn len(&self) -> usize { self.rows.len() }
    pub(super) fn parent(&self, index: usize) -> Option<usize> { self.parents.get(index).copied().flatten() }
    pub(super) fn visible_len(&self) -> usize { self.visible[1] }
    pub(super) fn has_children(&self, index: usize) -> bool {
        self.ends.get(index).is_some_and(|&end| end > index + 1)
    }
    pub(super) fn is_collapsed(&self, index: usize) -> bool { self.collapsed.contains(&index) }
    pub(super) fn scene_mesh_row(&self, node: usize) -> Option<usize> { self.scene_mesh_rows.get(&node).copied() }
    pub(super) fn mesh_row(&self, mesh: usize) -> Option<usize> { self.mesh_rows.get(&mesh).copied() }

    pub(super) fn is_scene_zero_row(&self, raw: usize) -> bool {
        // 同一节点可出现在多个场景中。眼睛只对应当前已实例化的 Scene0 分支。
        self.rows.first().is_some_and(|row| matches!(row.kind, Kind::Scene) && row.index == 0)
            && raw < self.ends[0]
    }

    pub(super) fn visible_at(&self, mut offset: usize) -> Option<usize> {
        if offset >= self.visible_len() { return None; }
        let mut node = 1;
        while node < self.size {
            let left = node * 2;
            if offset < self.visible[left] {
                node = left;
            } else {
                offset -= self.visible[left];
                node = left + 1;
            }
        }
        Some(node - self.size)
    }

    pub(super) fn toggle(&mut self, index: usize) -> bool {
        if !self.has_children(index) { return false; }
        let hide = if self.collapsed.remove(&index) { false } else { self.collapsed.insert(index); true };
        self.set_hidden(1, 0, self.size, index + 1, self.ends[index], hide);
        true
    }

    pub(super) fn start_branch_edit(&self, raw: usize, expand: bool) -> Option<BranchEdit> {
        if raw == usize::MAX {
            return (expand && !self.is_empty()).then_some(BranchEdit::Expand { start: 0, end: self.len() });
        }
        self.has_children(raw).then(|| if expand {
            BranchEdit::Expand { start: raw, end: self.ends[raw] }
        } else {
            BranchEdit::CollapseOther { cursor: 0, keep: raw }
        })
    }

    /// 展开目标的稳定父链并计算可见序号，沿用原区间树，跳过无关分支。
    pub(super) fn reveal(&mut self, raw: usize) -> Option<usize> {
        self.rows.get(raw)?;
        let mut ancestor = self.parent(raw);
        while let Some(parent) = ancestor {
            if self.is_collapsed(parent) { self.toggle(parent); }
            ancestor = self.parent(parent);
        }
        self.visible_position(raw)
    }

    pub(super) fn visible_position(&self, raw: usize) -> Option<usize> {
        self.rows.get(raw)?;
        let mut offset = 0;
        let mut node = self.size + raw;
        loop {
            if self.cover[node] > 0 { return None; }
            if node == 1 { return Some(offset); }
            if node % 2 == 1 { offset += self.visible[node - 1]; }
            node /= 2;
        }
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
        self.visible[node] = if self.cover[node] > 0 { 0 } else if end - start == 1 {
            usize::from(start < self.rows.len())
        } else {
            self.visible[node * 2] + self.visible[node * 2 + 1]
        };
    }
}

pub(super) enum BranchEdit {
    Expand { start: usize, end: usize },
    CollapseOther { cursor: usize, keep: usize },
}

impl BranchEdit {
    pub(super) fn advance(&mut self, tree: &mut Tree) -> (bool, bool) {
        let mut changed = false;
        for _ in 0..crate::ui::gltf_browser::MAX_GLTF_SCENE_MESH_ROWS_PER_FRAME {
            match self {
                Self::Expand { start, end } => {
                    let Some(raw) = tree.collapsed.range(*start..*end).next().copied() else { return (true, changed); };
                    changed |= tree.toggle(raw);
                    *start = raw + 1;
                }
                Self::CollapseOther { cursor, keep } => {
                    let raw = *cursor;
                    let Some(&end) = tree.ends.get(raw) else { return (true, changed); };
                    // 只走保留节点的祖先与各级兄弟边界，整棵无关子树直接略过。
                    if raw < *keep && *keep < end {
                        if tree.is_collapsed(raw) { changed |= tree.toggle(raw); }
                        *cursor += 1;
                    } else {
                        if raw != *keep && tree.has_children(raw) && !tree.is_collapsed(raw) { changed |= tree.toggle(raw); }
                        *cursor = end;
                    }
                }
            }
        }
        (false, changed)
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Document {
    scenes: Vec<Scene>,
    nodes: Vec<Node>,
    meshes: Vec<Mesh>,
    skins: Vec<Skin>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Scene {
    name: Name,
    nodes: Vec<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    name: Name,
    children: Vec<usize>,
    mesh: Option<usize>,
    skin: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Mesh {
    name: Name,
    primitives: Vec<IgnoredAny>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Skin {
    name: Name,
    joints: Vec<usize>,
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消 GLB 结构读取".into());
    }
    Ok(())
}

pub(super) fn read_json(
    root: &Path,
    relative: &str,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    active(cancel)?;
    read_json_file(&mut open_asset(root, relative)?, cancel)
}

/// 树和右侧属性使用同一只读路径门，文件符号链接也须留在工程资产根内。
pub(in super::super) fn open_asset(root: &Path, relative: &str) -> Result<File, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = feathrise_editor_assets::files::safe_asset_path(&root, relative)?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("文件不属于当前工程资产目录".into());
    }
    File::open(path).map_err(|error| error.to_string())
}

pub(in super::super) fn read_json_file(file: &mut File, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    active(cancel)?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    let mut header = [0; 20];
    file.read_exact(&mut header)
        .map_err(|error| error.to_string())?;
    let word = |at| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let length = word(12) as usize;
    if &header[..4] != b"glTF"
        || word(4) != 2
        || u64::from(word(8)) != before.len()
        || &header[16..] != b"JSON"
        || length == 0
        || length > MAX_JSON
        || 20 + length as u64 > before.len()
    {
        return Err("GLB 2.0 元数据无效或超过 16 MiB 读取预算".into());
    }
    // 只读目录块，网格、贴图和动画二进制仍由原资源加载器持有。
    let mut bytes = vec![0; length];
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
    fn push(
        rows: &mut Vec<Row>,
        kind: Kind,
        index: usize,
        name: &Name,
        depth: usize,
    ) -> Result<(), String> {
        if rows.len() == MAX_ROWS || depth > MAX_DEPTH {
            return Err("GLB 结构超过 65536 行或 128 层的查看预算".into());
        }
        rows.push(Row {
            kind,
            index,
            name: name.clone(),
            depth,
        });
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
            Self::push(&mut self.rows, kind, index, &node.name, depth)?;
            if let Some(mesh) = node.mesh {
                let item = self
                    .document
                    .meshes
                    .get(mesh)
                    .ok_or("GLB 节点引用了无效网格")?;
                Self::push(
                    &mut self.rows,
                    Kind::Mesh(item.primitives.len()),
                    mesh,
                    &item.name,
                    depth + 1,
                )?;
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
                )?;
                self.skins[skin] = true;
            }
            pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Row>, String> {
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
        let scene_count = self.document.scenes.len();
        for index in 0..scene_count {
            active(self.cancel)?;
            let scene = &mut self.document.scenes[index];
            Self::push(&mut self.rows, Kind::Scene, index, &scene.name, 0)?;
            let roots = std::mem::take(&mut scene.nodes);
            self.walk(roots, 1, index + 1)?;
        }
        let loose: Vec<_> = self
            .parented
            .iter()
            .enumerate()
            .filter_map(|(index, &parented)| {
                (!parented && self.visited[index] == 0).then_some(index)
            })
            .collect();
        if !loose.is_empty() {
            Self::push(&mut self.rows, Kind::LooseNodes, 0, &Name::default(), 0)?;
            self.walk(loose, 1, scene_count + 1)?;
        }
        if self.visited.contains(&0) {
            return Err("GLB 包含无法从父级访问的节点".into());
        }
        if self.meshes.contains(&false) || self.skins.contains(&false) {
            Self::push(&mut self.rows, Kind::LooseAssets, 0, &Name::default(), 0)?;
            for (index, item) in self.document.meshes.iter().enumerate() {
                active(self.cancel)?;
                if !self.meshes[index] {
                    Self::push(
                        &mut self.rows,
                        Kind::Mesh(item.primitives.len()),
                        index,
                        &item.name,
                        1,
                    )?;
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
                    )?;
                }
            }
        }
        Ok(self.rows)
    }
}

pub(super) fn decode(bytes: &[u8], cancel: &AtomicBool) -> Result<Vec<Row>, String> {
    active(cancel)?;
    let document: Document =
        serde_json::from_slice(bytes).map_err(|error| format!("GLB 结构解析失败：{error}"))?;
    let nodes = document.nodes.len();
    if [
        nodes,
        document.scenes.len(),
        document.meshes.len(),
        document.skins.len(),
    ]
    .into_iter()
    .any(|count| count > MAX_ROWS)
    {
        return Err("GLB 结构超过查看预算".into());
    }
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
    .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_edits_preserve_the_target_subtree_and_its_ancestors() {
        let rows = [0, 1, 2, 1, 2, 0, 1].into_iter().enumerate()
            .map(|(index, depth)| Row { kind: Kind::Node, index, depth, name: Name::default() }).collect();
        let mut tree = Tree::new(rows, &AtomicBool::new(false)).unwrap();
        tree.toggle(0);
        tree.toggle(1);
        let mut isolate = tree.start_branch_edit(3, false).unwrap();
        assert_eq!(isolate.advance(&mut tree), (true, true));
        assert_eq!((0..tree.visible_len()).filter_map(|index| tree.visible_at(index)).collect::<Vec<_>>(), [0, 1, 3, 4, 5]);

        let mut expand = tree.start_branch_edit(0, true).unwrap();
        assert_eq!(expand.advance(&mut tree), (true, true));
        assert_eq!((0..tree.visible_len()).filter_map(|index| tree.visible_at(index)).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
        assert!(tree.is_collapsed(5), "展开只改变目标分支和其后代");
    }

    #[test]
    fn nested_folds_preserve_child_state_and_visible_order() {
        let cancel = AtomicBool::new(false);
        let rows = decode(br#"{
            "scenes":[{"nodes":[0,3]}],
            "nodes":[{"children":[1]},{"children":[2]},{},{}]
        }"#, &cancel).unwrap();
        let mut tree = Tree::new(rows, &cancel).unwrap();
        let visible = |tree: &Tree| (0..tree.visible_len()).map(|index| tree.visible_at(index).unwrap()).collect::<Vec<_>>();
        assert_eq!(visible(&tree), [0, 1, 2, 3, 4]);
        assert!(tree.toggle(2));
        assert_eq!(visible(&tree), [0, 1, 2, 4]);
        assert!(tree.toggle(1));
        assert_eq!(visible(&tree), [0, 1, 4]);
        assert!(tree.toggle(1));
        assert_eq!(visible(&tree), [0, 1, 2, 4]);
        assert!(tree.toggle(2));
        assert_eq!(visible(&tree), [0, 1, 2, 3, 4]);
        assert!(!tree.toggle(3));
        assert_eq!(tree.visible_at(5), None);
    }

    #[test]
    fn shows_real_scene_nodes_meshes_and_unattached_skin() {
        let rows = decode(
            br#"{
            "scenes":[{"name":"Main","nodes":[1]}],
            "nodes":[{"name":"Joint"}, {"name":"Root","children":[0],"mesh":0}],
            "meshes":[{"name":"Body","primitives":[{"attributes":{"POSITION":0}}]}],
            "skins":[{"joints":[0]}]
        }"#,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 1, 2, 2, 0, 1]
        );
        assert!(matches!(rows[0].kind, Kind::Scene));
        assert_eq!(rows[0].name.source(), "Main");
        assert_eq!(rows[1].name.source(), "Root");
        assert!(matches!(rows[2].kind, Kind::Mesh(1)));
        assert!(matches!(rows[3].kind, Kind::Joint));
        assert!(matches!(rows[5].kind, Kind::Skin(1)));
    }

    #[test]
    fn viewport_selects_the_scene_zero_instance_of_a_shared_mesh() {
        let cancel = AtomicBool::new(false);
        let rows = decode(br#"{
            "scenes":[{"nodes":[0,1]},{"nodes":[2]}],
            "nodes":[{"mesh":0},{"mesh":0},{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
        }"#, &cancel).unwrap();
        let tree = Tree::new(rows, &cancel).unwrap();
        assert_eq!(tree.scene_mesh_row(0), Some(2));
        assert_eq!(tree.scene_mesh_row(1), Some(4));
        assert_eq!(tree.scene_mesh_row(2), None);
        assert_eq!(tree.mesh_row(0), Some(2)); // 独立图元没有所属节点，定位到首个对应网格。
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
