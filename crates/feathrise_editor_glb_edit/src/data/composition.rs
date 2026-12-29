//! GLB 内容选择与跨文件片段组装。所有跨文件通道都重新绑定目标节点，沿用原片段保存器。

use super::{reader::{array, index_field}, types::*};
use crate::types::{PoseDraft, PoseProperty};
use bevy::prelude::{Mat4, Quat, Transform, Vec3};
use serde_json::Value;
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum ContentKind {
    #[default]
    Animation,
    Node,
    Skin,
    Material,
    Texture,
    Image,
    Camera,
}

impl ContentKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Animation => "animations",
            Self::Node => "nodes",
            Self::Skin => "skins",
            Self::Material => "materials",
            Self::Texture => "textures",
            Self::Image => "images",
            Self::Camera => "cameras",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Animation => "动画",
            Self::Node => "对象",
            Self::Skin => "骨架",
            Self::Material => "材质",
            Self::Texture => "纹理",
            Self::Image => "图像",
            Self::Camera => "相机",
        }
    }
}

/// 动作使用当前作者会话的稳定 ID；其余资源使用同一份 GLB 的原始数组索引。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContentItem {
    pub kind: ContentKind,
    pub id: usize,
}

/// 选区按可见行区间记录，大型文件全选只产生一个区间；实际资源列表在后台冻结的文档中展开。
#[derive(Clone, Copy, Debug)]
pub struct ContentSpan {
    pub kind: ContentKind,
    pub first: usize,
    pub last: usize,
}

/// 一次粘贴的节点索引和映射缓存可供整批片段复用。同层重名在源和目标两端都视为歧义。
pub struct DirectClipMapping<'a> {
    source: &'a AnimationDocument,
    target: &'a AnimationDocument,
    source_children: HashMap<(Option<usize>, &'a str), Option<usize>>,
    target_children: HashMap<(Option<usize>, &'a str), Option<usize>>,
    mapped: HashMap<usize, usize>,
    owners: Vec<u8>,
}

fn check_import(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) { Err("本次动作导入已取消".into()) } else { Ok(()) }
}

fn named_children(
    document: &AnimationDocument,
    indices: impl IntoIterator<Item = usize>,
) -> HashMap<(Option<usize>, &str), Option<usize>> {
    let mut names = HashMap::new();
    for i in indices {
        if let Some(name) = document.source.json["nodes"][i]["name"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            names
                .entry((document.nodes[i].parent, name))
                .and_modify(|id| *id = None)
                .or_insert(Some(i));
        }
    }
    names
}

impl AnimationDocument {
    pub fn resolve_content(&self, spans: &[ContentSpan]) -> Result<Vec<ContentItem>, String> {
        self.resolve_content_checked(spans, || false)
    }

    pub fn resolve_content_cancellable(
        &self, spans: &[ContentSpan], cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<ContentItem>, String> {
        self.resolve_content_checked(spans, || cancel.load(std::sync::atomic::Ordering::Acquire))
    }

    /// 多次 Ctrl+Shift 可反复覆盖同一段。先校验所有端点，再按种类和起点跳过已经展开的行。
    /// 原调用按 ContentItem 排序，逆序显示的片段仍须按稳定编号交付。
    pub fn resolve_content_checked(
        &self, spans: &[ContentSpan], cancelled: impl Fn() -> bool,
    ) -> Result<Vec<ContentItem>, String> {
        let check = || if cancelled() { Err("已取消所选内容处理".to_owned()) } else { Ok(()) };
        check()?;
        let mut ranges = std::collections::BTreeMap::new();
        for &ContentSpan { kind, first, last } in spans {
            check()?;
            if first > last || last >= self.content_count(kind) {
                return Err("来源内容已改变，请重新选择".into());
            }
            let end = ranges.entry((kind, first)).or_insert(last);
            *end = (*end).max(last);
        }
        let mut result = std::collections::BTreeSet::new();
        let mut previous = None;
        for ((kind, first), last) in ranges {
            check()?;
            let start = match previous {
                Some((old, end)) if old == kind => first.max(end),
                _ => first,
            };
            if start > last { continue; }
            previous = Some((kind, last + 1));
            for row in start..=last {
                check()?;
                let id = if kind == ContentKind::Animation { self.clips[row].source_index } else { row };
                result.insert(ContentItem { kind, id });
            }
        }
        let mut selected = Vec::with_capacity(result.len());
        for item in result {
            check()?;
            selected.push(item);
        }
        check()?;
        Ok(selected)
    }

    pub fn content_count(&self, kind: ContentKind) -> usize {
        if kind == ContentKind::Animation {
            self.clips.len()
        } else {
            array(&self.source.json, kind.key()).len()
        }
    }

    pub fn content_at(&self, kind: ContentKind, row: usize) -> Option<(ContentItem, String)> {
        if kind == ContentKind::Animation {
            let clip = self.clips.get(row)?;
            return Some((
                ContentItem {
                    kind,
                    id: clip.source_index,
                },
                clip.name.clone(),
            ));
        }
        let entry = array(&self.source.json, kind.key()).get(row)?;
        let name = entry["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} {}", kind.label(), row + 1));
        Some((ContentItem { kind, id: row }, name))
    }

    pub fn selected_clip(&self, id: usize) -> Result<&Clip, String> {
        let clip = self
            .clips
            .iter()
            .find(|c| c.source_index == id)
            .ok_or("所选片段已改变")?;
        self.check_complete_channels(clip)?;
        Ok(clip)
    }

    /// 预检和实际映射使用相同的骨架编号。多个网格引用同一个 skin 时只有一个落点。
    pub fn clip_import_skins(&self, adapt: bool, cancel: &AtomicBool) -> Result<Vec<usize>, String> {
        check_import(cancel)?;
        let visible = self.scene_node_indices().into_iter().collect();
        Ok(self.clip_import_bindings(&visible, cancel)?.into_iter()
            .filter_map(|(id, meshes)| (!adapt || !meshes.is_empty()).then_some(id)).collect())
    }

    fn clip_import_bindings(&self, visible: &HashSet<usize>, cancel: &AtomicBool) -> Result<BTreeMap<usize, Vec<usize>>, String> {
        let json = &self.source.json;
        let mut skins = BTreeMap::<usize, Vec<usize>>::new();
        let mut elsewhere = HashSet::new();
        for (index, node) in array(json, "nodes").iter().enumerate() {
            check_import(cancel)?;
            if node.get("skin").is_none() { continue; }
            if !visible.contains(&index) || node.get("mesh").is_none() {
                if let Ok(id) = index_field(node, "skin") { elsewhere.insert(id); }
                continue;
            }
            let skin = index_field(node, "skin")?;
            let mesh = index_field(node, "mesh")?;
            if skin >= array(json, "skins").len() || mesh >= array(json, "meshes").len() {
                return Err(format!("目标节点 {index} 的骨架或网格引用已失效"));
            }
            skins.entry(skin).or_default().push(index);
        }
        // 单独加入的 Skin 没有网格引用。仅在整套关节可见且绑定有效时提供，其他场景引用和损坏的闲置项不参与。
        let unused = (0..array(json, "skins").len()).filter(|id| !skins.contains_key(id) && !elsewhere.contains(id));
        for id in self.independent_skins(unused, visible, cancel)? {
            skins.insert(id, Vec::new());
        }
        Ok(skins)
    }

    /// 直接粘贴和人形适配的范围都由同一套实际关节决定，不能把另一套同名角色当成候选。
    pub(crate) fn clip_import_joints(&self, skin: usize, cancel: &AtomicBool) -> Result<HashSet<usize>, String> {
        let (owners, joints) = self.clip_import_scope(skin, &self.scene_node_indices(), true, cancel)?;
        // 人形适配为整套映射生成旋转曲线。共享驱动关节会让未选角色也随之运动。
        if joints.iter().any(|&joint| owners[joint] == 3) {
            return Err("所选骨架与其他骨架共用驱动关节，无法独立适配".into());
        }
        Ok(joints)
    }

    fn visible_joints(&self, skin: usize, visible: &HashSet<usize>, cancel: &AtomicBool) -> Result<HashSet<usize>, String> {
        let mut joints = HashSet::new();
        for joint in array(&self.source.json["skins"][skin], "joints") {
            check_import(cancel)?;
            let index = joint.as_u64().and_then(|v| usize::try_from(v).ok())
                .filter(|i| visible.contains(i)).ok_or_else(|| format!("骨架 {skin} 的关节无法从当前场景到达"))?;
            if !joints.insert(index) { return Err(format!("骨架 {skin} 重复引用关节 {index}")); }
        }
        if joints.is_empty() { return Err(format!("骨架 {skin} 没有可用关节")); }
        Ok(joints)
    }

    /// 位 1 为所选皮肤，位 2 为其他皮肤。共享祖先只能用于路径核对，不能直接写入动画。
    fn clip_import_scope(&self, skin: usize, target: &[usize], adapt: bool, cancel: &AtomicBool)
        -> Result<(Vec<u8>, HashSet<usize>), String> {
        let visible: HashSet<_> = target.iter().copied().collect();
        let mut owners = vec![0u8; self.nodes.len()];
        let mut selected = None;
        for (id, meshes) in self.clip_import_bindings(&visible, cancel)? {
            // 独立骨架可直接接收同路径动作。人形适配仍须使用目标模型实际蒙皮的关节。
            if adapt && id == skin && meshes.is_empty() { return Err("请选择已绑定目标网格的骨架进行适配".into()); }
            let bit = if id == skin { 1 } else { 2 };
            for index in meshes { owners[index] |= bit; }
            let joints = self.visible_joints(id, &visible, cancel)?;
            for &joint in &joints { owners[joint] |= bit; }
            if id == skin { selected = Some(joints); }
        }
        // Scene0 遍历先父后子。向上合并归属，再让辅助挂点继承最近的骨架分支。
        for &node in target.iter().rev() {
            check_import(cancel)?;
            if let Some(parent) = self.nodes[node].parent {
                let owner = owners[node];
                owners[parent] |= owner;
            }
        }
        for &node in target {
            check_import(cancel)?;
            if owners[node] == 0 && let Some(parent) = self.nodes[node].parent { owners[node] = owners[parent]; }
        }
        Ok((owners, selected.ok_or("目标骨架已不在当前场景中")?))
    }

    pub fn direct_clip_mapping<'a>(&'a self, source: &'a Self, skin: Option<usize>, cancel: &AtomicBool)
        -> Result<DirectClipMapping<'a>, String> {
        check_import(cancel)?;
        let mut target = self.scene_node_indices();
        let mut owners = Vec::new();
        if let Some(skin) = skin {
            owners = self.clip_import_scope(skin, &target, false, cancel)?.0;
            target.retain(|&node| owners[node] & 1 != 0);
        }
        // 单骨架和无骨架不经过上面的范围计算，建表时也必须能中断。残缺名称表绝不返回给映射器。
        let running = |_: &usize| !cancel.load(std::sync::atomic::Ordering::Acquire);
        let mut direct = DirectClipMapping {
            source, target: self, owners,
            source_children: HashMap::new(), target_children: HashMap::new(), mapped: HashMap::new(),
        };
        if skin.is_none() && std::sync::Arc::ptr_eq(&self.source_identity, &source.source_identity) {
            // 同一作者来源按 Scene0 原编号定位，避免同名关节串到另一角色。跨文件仍逐级验证名称与静置姿态。
            direct.mapped.extend(target.into_iter().take_while(running).map(|id| (id, id)));
        } else {
            direct.source_children = named_children(source, (0..source.nodes.len()).take_while(running));
            direct.target_children = named_children(self, target.into_iter().take_while(running));
        }
        check_import(cancel)?;
        Ok(direct)
    }

    pub fn new_imported_clip(&self, name: &str) -> Clip {
        Clip {
            name: name.into(),
            events: Default::default(),
            channels: Vec::new(),
            source_index: self.next_clip_index(),
        }
    }
}

/// 直接粘贴动画和姿势库共用逐层映射。姿势库只保留必要祖先及静置矩阵，
/// 文件重排节点后仍按名称与层级匹配，不拿旧文件的数组下标写入新角色。
fn visit_chain(
    source: &AnimationDocument, names: &HashMap<(Option<usize>, &str), Option<usize>>,
    mapped: &mut HashMap<usize, usize>, node: usize,
    mut visit: impl FnMut(usize, Option<usize>, &str, Mat4) -> Result<usize, String>,
) -> Result<usize, String> {
    let mut path = Vec::new();
    let mut ancestor = Some(node);
    while let Some(index) = ancestor.filter(|i| !mapped.contains_key(i)) {
        let node = source.nodes.get(index).ok_or("动画源节点无效")?;
        path.push(index);
        ancestor = node.parent;
        if path.len() > source.nodes.len() { return Err("动作节点父级存在循环".into()); }
    }
    let mut parent = ancestor.and_then(|i| mapped.get(&i).copied());
    for index in path.into_iter().rev() {
        let raw = &source.source.json["nodes"][index];
        let name = raw["name"].as_str().filter(|s| !s.is_empty())
            .ok_or("动作存在无名祖先或目标，无法确定跨文件映射")?;
        if names.get(&(source.nodes[index].parent, name)).copied().flatten() != Some(index) {
            return Err(format!("来源中存在同层重名节点「{name}」"));
        }
        let target = visit(index, parent, name, super::structure::local_matrix(raw)?)?;
        mapped.insert(index, target);
        parent = Some(target);
    }
    Ok(mapped[&node])
}

fn target_node(
    target: &AnimationDocument, names: &HashMap<(Option<usize>, &str), Option<usize>>,
    parent: Option<usize>, name: &str, from: Mat4,
) -> Result<usize, String> {
    let index = names.get(&(parent, name)).copied().flatten()
        .ok_or_else(|| format!("目标中找不到唯一的同层节点「{name}」"))?;
    let to = super::structure::local_matrix(&target.source.json["nodes"][index])?;
    if !from.is_finite() || !from.abs_diff_eq(to, 1e-5) {
        return Err(format!("节点「{name}」的静置坐标不同"));
    }
    Ok(index)
}

// 顺序为父行、节点名、静置矩阵、局部 TRS。只用来定位的祖先不附带姿势，避免误写容器。
type PoseEntry = (Option<usize>, String, [f32; 16], Option<([f32; 3], [f32; 4], [f32; 3])>);

impl AnimationDocument {
    pub fn capture_pose(&self, local: &[Transform]) -> Result<Value, String> {
        let names = named_children(self, 0..self.nodes.len());
        let mut mapped = HashMap::new();
        let mut rows: Vec<PoseEntry> = Vec::new();
        for &node in &self.source.animation_nodes {
            if !self.can_animate_node(node) { return Err("姿势包含不可写的矩阵节点".into()); }
            let row = visit_chain(self, &names, &mut mapped, node, |_, parent, name, bind| {
                rows.push((parent, name.to_owned(), bind.to_cols_array(), None));
                Ok(rows.len() - 1)
            })?;
            let t = local.get(node).filter(|t| t.is_finite()).ok_or("姿势包含无效变换")?;
            rows[row].3 = Some((t.translation.to_array(), t.rotation.to_array(), t.scale.to_array()));
        }
        if rows.is_empty() { return Err("当前片段没有可保存的骨骼姿势".into()); }
        serde_json::to_value(rows).map_err(|e| e.to_string())
    }

    pub fn restore_pose(&self, value: &Value) -> Result<PoseDraft, String> {
        let rows: Vec<PoseEntry> = serde_json::from_value(value.clone()).map_err(|e| format!("姿势格式无效：{e}"))?;
        let names = named_children(self, if array(&self.source.json, "scenes").is_empty() {
            (0..self.nodes.len()).collect()
        } else { self.scene_node_indices() });
        let mut mapped = Vec::with_capacity(rows.len());
        let mut draft = PoseDraft::default();
        let mut used = std::collections::HashSet::new();
        for (parent, name, bind, trs) in rows {
            let parent = parent.map(|i| mapped.get(i).copied().ok_or("姿势父级无效")).transpose()?;
            let node = target_node(self, &names, parent, &name, Mat4::from_cols_array(&bind))?;
            if !used.insert(node) { return Err(format!("姿势中重复指定了「{name}」")); }
            mapped.push(node);
            let Some((t, r, s)) = trs else { continue; };
            let transform = Transform { translation: Vec3::from_array(t), rotation: Quat::from_array(r).normalize(),
                scale: Vec3::from_array(s) };
            if !transform.is_finite() || !self.can_animate_node(node) { return Err(format!("「{name}」姿势无效或不可写")); }
            for property in PoseProperty::ALL { draft.set(node, transform, property); }
        }
        if draft.is_empty() { return Err("姿势没有可写的关节".into()); }
        Ok(draft)
    }
}

impl DirectClipMapping<'_> {
    /// 直接匹配需要祖先、名字和静置坐标逐级等价。不同文件中的数组序号永远不是节点身份。
    pub fn copy(&mut self, clip: &Clip, check: impl Fn() -> Result<(), String>) -> Result<Clip, String> {
        let source = self.source;
        let mapped = &mut self.mapped;
        let mut result = self.target.new_imported_clip(&clip.name);
        result.events = clip.events.clone();
        for channel in &clip.channels {
            check()?;
            if channel.is_material() {
                if channel.keys.is_empty() { continue; }
                return Err("此片段包含材质动画，跨文件映射无法核对目标材质槽".into());
            }
            // 原直接映射只核对节点身份，不能由此确认两个网格的形态键索引含义相同。
            if channel.path == "weights" {
                return Err("此片段包含形态键权重，当前跨文件映射无法核对目标网格".into());
            }
            let index = visit_chain(source, &self.source_children, mapped, channel.node, |_, parent, name, bind| {
                target_node(self.target, &self.target_children, parent, name, bind)
            })?;
            if self.owners.get(index) == Some(&3) {
                return Err(format!("「{}」属于多套骨架，无法确定动作归属", channel.node_name));
            }
            if !self.target.can_animate_node(index) {
                return Err(format!("节点「{}」不可写入 TRS 通道", channel.node_name));
            }
            let mut channel = channel.clone();
            channel.node = index;
            channel.node_name.clone_from(&self.target.nodes[index].name);
            result.push_existing_channel(channel)?;
        }
        // 同骨架直接粘贴只需一条曲线延伸至显式结束帧，其余键值和切线原样保留。
        let duration = source.clip_duration(clip);
        if duration > result.duration() && let Some(channel) = result.channels.first_mut() {
            channel.hold_until(duration);
        }
        Ok(result)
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
