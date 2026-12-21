//! 只借用当前已发布的层级快照，按成员与路径预算拼合主文件、引用实例和显式文件夹。

use super::main_file::MainFile;
use crate::placement_folders::PlacementFolders;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementEditorMetadata};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::Weak};

/// 已发布文件夹中各开关打开的成员数，含折叠的后代。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupToggleSummary {
    pub visible: usize,
    pub locked: usize,
    pub participating: usize,
}

/// 草稿摆放签名只保存影响浏览树身份和展示的字段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacementSignature {
    pub editor: std::sync::Arc<feathrise_scene_content::ScenePlacementEditorMetadata>,
    /// 稳定实例ID。
    pub placement_id: String,
    /// Scene0来源路径。
    pub asset_path: String,
    /// 文件内目标决定根是否可展开，以及根行显示Scene0还是精确primitive。
    pub asset_target: ScenePlacementAssetTarget,
}

impl PlacementSignature {
    pub fn is_embedded_in(&self, main_glb_path: Option<&str>) -> bool {
        // 内置网格尚可处于草稿。Blender 网格由本场景 GLB 中的子资产表示。
        main_glb_path.is_some_and(|path| {
            self.asset_target.is_builtin()
                || (matches!(self.asset_target, ScenePlacementAssetTarget::Primitive { .. } | ScenePlacementAssetTarget::Mesh { .. })
                    && self.asset_path == path)
        })
    }
}

pub struct Hierarchy<'a> {
    pub signature: &'a [PlacementSignature],
    pub main_glb_path: Option<&'a str>,
    pub main_file: Option<&'a MainFile>,
    pub expanded_groups: &'a BTreeSet<String>,
    pub placement_group_names: &'a BTreeSet<String>,
    pub object_folders: &'a Weak<PlacementFolders>,
    pub placement_record_indices: &'a HashMap<String, usize>,
    pub participates: fn(&ScenePlacementEditorMetadata) -> bool,
}

impl<'a> Hierarchy<'a> {
    pub fn builtin_placement(&self, id: &str) -> Option<&'a PlacementSignature> {
        self.signature.get(*self.placement_record_indices.get(id)?).filter(|placement|
            placement.asset_target.is_builtin() && self.main_glb_path.is_some()
                && !self.placement_hidden_in_tree(id))
    }

    pub fn placement_hidden_in_tree(&self, id: &str) -> bool {
        self.main_file.as_ref().is_some_and(|main| main.placement_hidden(id))
    }
}

pub enum RootToken {
    Group {
        name: String,
        first_member: Option<usize>,
        depth: usize,
        count: usize,
        toggles: GroupToggleSummary,
        collapsed: bool,
        expandable: bool,
    },
    Placement {
        index: usize,
        depth: usize,
    },
}

struct GroupMembers {
    all_embedded: bool,
    indices: Vec<usize>,
    toggles: GroupToggleSummary,
}

struct FolderVisit {
    name: String,
    row: Option<usize>,
    depth: usize,
    embedded: bool,
    expanded: bool,
    indices: std::vec::IntoIter<usize>,
    first_member: Option<usize>,
    count: usize,
    toggles: GroupToggleSummary,
}

#[derive(Default)]
pub struct RootProjection {
    pub linear: bool,
    cursor: usize,
    groups: BTreeMap<String, BTreeMap<String, GroupMembers>>, // 按直属父级归档，空键是根。
    current: Vec<FolderVisit>,
    main_roots: Vec<RootToken>,
    pub draft_builtin_roots: Vec<usize>,
    roots: Vec<RootToken>,
    captured: bool,
    folder_cursor: Option<String>,
    folders_captured: bool,
    complete: bool,
}

impl RootProjection {
    #[cfg(any(test, feature = "test-support"))]
    pub fn captured_count(&self) -> usize { self.cursor }

    pub fn advance(&mut self, state: &Hierarchy<'_>) -> bool {
        if self.complete {
            return true;
        }
        let folders = state.object_folders.upgrade();
        if state.placement_group_names.is_empty() && state.main_glb_path.is_none()
            && folders.as_ref().is_none_or(|folders| folders.is_empty()) {
            self.linear = true;
            self.complete = true;
            return true; // 无目录时按摆放顺序生成树行，沿用每帧256行预算。
        }
        if !self.captured {
            let end = (self.cursor + 256).min(state.signature.len());
            let start = self.cursor;
            let mut bytes = 0;
            while self.cursor < end {
                let index = self.cursor;
                let placement = &state.signature[index];
                let group = &placement.editor.group;
                let parent = folders.as_deref().and_then(|folders| folders.parent(group)).unwrap_or_default();
                bytes += group.len() + parent.len();
                if bytes > 128 * 1024 && self.cursor > start {
                    break;
                }
                if state.placement_hidden_in_tree(&placement.placement_id) {
                    self.cursor += 1;
                    continue;
                }
                let embedded = placement.is_embedded_in(state.main_glb_path);
                if embedded && group.is_empty() && let Some(file) = state.main_file.as_ref() {
                    if file.raw_for_placement(&placement.placement_id).is_some() {
                        self.cursor += 1;
                        continue;
                    }
                    if !file.file.index.scene_zero().is_empty() && state.builtin_placement(&placement.placement_id).is_some() {
                        // 这些内置对象保存后会成为场景 0 的直属节点。草稿也挂在这个父级。
                        self.draft_builtin_roots.push(index);
                        self.cursor += 1;
                        continue;
                    }
                }
                if group.is_empty() {
                    self.push_root(embedded, RootToken::Placement { index, depth: 0 });
                } else {
                    let members = self.groups.entry(parent.to_owned()).or_default().entry(group.clone()).or_insert_with(|| GroupMembers {
                        all_embedded: embedded,
                        indices: Vec::new(),
                        toggles: GroupToggleSummary::default(),
                    });
                    // 跨来源仍用同一个逻辑组，保持原组命令的成员范围。
                    members.all_embedded &= embedded;
                    members.indices.push(index);
                    members.toggles.visible += usize::from(!placement.editor.hidden);
                    members.toggles.locked += usize::from(placement.editor.locked);
                    members.toggles.participating += usize::from((state.participates)(&placement.editor));
                }
                self.cursor += 1;
            }
            self.captured = self.cursor == state.signature.len();
            if !self.captured {
                return false;
            }
        }
        if !self.folders_captured && let Some(folders) = folders {
            let mut names = folders.names_after(self.folder_cursor.as_deref());
            for name in names.by_ref().take(256) {
                // 显式登记的分支属于场景归类层，即使没有直属模型。
                let parent = folders.parent(name).unwrap_or_default();
                self.groups.entry(parent.to_owned()).or_default().entry(name.to_owned()).or_insert_with(|| GroupMembers {
                    all_embedded: false, indices: Vec::new(), toggles: GroupToggleSummary::default(),
                }).all_embedded = false;
                self.folder_cursor = Some(name.to_owned());
            }
            self.folders_captured = names.next().is_none();
            if !self.folders_captured { return false; }
        }
        // 深度优先，每次只消费一个文件夹边界或一条可见摆放。先列子文件夹，再列直属模型。
        for _ in 0..256 {
            let parent = self.current.last();
            let key = parent.map_or("", |parent| parent.name.as_str());
            if let Some((name, members)) = self.groups.get_mut(key).and_then(BTreeMap::pop_first) {
                let depth = parent.map_or(0, |parent| parent.depth + 1);
                let visible = parent.is_none_or(|parent| parent.expanded);
                let embedded = parent.map_or(members.all_embedded, |parent| parent.embedded);
                let collapsed = !state.expanded_groups.contains(&name);
                // 下一级即使只有空文件夹，也应当可以展开。
                let expandable = !members.indices.is_empty()
                    || self.groups.get(&name).is_some_and(|children| !children.is_empty());
                let row = visible.then(|| self.push_root(embedded, RootToken::Group {
                    name: name.clone(), depth, collapsed, expandable, first_member: None,
                    count: 0, toggles: GroupToggleSummary::default(),
                }));
                self.current.push(FolderVisit {
                    name, row, depth, embedded, expanded: visible && !collapsed,
                    first_member: members.indices.first().copied(), count: members.indices.len(),
                    indices: members.indices.into_iter(), toggles: members.toggles,
                });
                continue;
            }
            let Some(folder) = self.current.last_mut() else { self.complete = true; return true; };
            if folder.expanded && let Some(index) = folder.indices.next() {
                let (embedded, depth) = (folder.embedded, folder.depth + 1);
                self.push_root(embedded, RootToken::Placement { index, depth });
                continue;
            }
            let folder = self.current.pop().expect("已确认当前文件夹");
            self.finish_folder(folder);
        }
        false
    }

    fn push_root(&mut self, embedded: bool, token: RootToken) -> usize {
        let roots = if embedded { &mut self.main_roots } else { &mut self.roots };
        let row = roots.len();
        roots.push(token);
        row
    }

    fn finish_folder(&mut self, folder: FolderVisit) {
        // 每条父级边只汇总一次，折叠后的 GLB 仍参与祖先计数和整夹操作。
        if let Some(parent) = self.current.last_mut() {
            parent.count += folder.count;
            parent.toggles.visible += folder.toggles.visible;
            parent.toggles.locked += folder.toggles.locked;
            parent.toggles.participating += folder.toggles.participating;
            if let Some(first) = folder.first_member {
                parent.first_member = Some(parent.first_member.map_or(first, |old| old.min(first)));
            }
        }
        if let Some(row) = folder.row {
            let roots = if folder.embedded { &mut self.main_roots } else { &mut self.roots };
            if let RootToken::Group { count, first_member, toggles, .. } = &mut roots[row] {
                *count = folder.count;
                *first_member = folder.first_member;
                *toggles = folder.toggles;
            }
        }
    }

    pub fn main_glb_root_count(&self) -> usize {
        self.main_roots.len()
    }

    pub fn root(&self, index: usize) -> Option<&RootToken> {
        self.main_roots.get(index).or_else(|| self.roots.get(index - self.main_roots.len()))
    }

    /// 投影索引随原行草稿逐项释放。
    pub fn retire_one(&mut self) -> bool {
        if self.roots.pop().is_some() || self.main_roots.pop().is_some() {
            return false;
        }
        if let Some(folder) = self.current.last_mut() {
            if folder.indices.next().is_none() { self.current.pop(); }
            return false;
        }
        if let Some(mut children) = self.groups.first_entry() {
            if let Some(mut group) = children.get_mut().first_entry() {
                if group.get_mut().indices.pop().is_none() { group.remove_entry(); }
            } else {
                children.remove_entry();
            }
            return false;
        }
        true
    }
}
