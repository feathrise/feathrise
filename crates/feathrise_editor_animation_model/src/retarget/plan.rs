//! 属性页、角色试播和整批适配共用的骨架对应表。左右列保存各自文档的节点号，绝不跨文件复用序号。
use crate::data::{AnimationDocument, Node};
use super::JointProfile;
pub use feathrise_scene_content::humanoid::CORE_JOINTS;
use feathrise_scene_content::humanoid::Index;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const OPTIONAL: &[&str] = &[
    "Spine1", "Spine2", "Neck", "LeftShoulder", "RightShoulder", "LeftToeBase", "RightToeBase",
];

/// 人形定义与重定向都找最近的已映射祖先。只有重定向来源需要收集被跳过的辅助骨旋转。
pub fn mapped_parent(nodes: &[Node], node: usize, mapped: impl Fn(usize) -> bool,
    mut skipped: impl FnMut(usize)) -> Option<usize> {
    let mut parent = nodes.get(node)?.parent;
    for _ in 0..nodes.len() {
        let index = parent?;
        if mapped(index) { return Some(index); }
        skipped(index);
        parent = nodes.get(index)?.parent;
    }
    None
}

pub struct Pair {
    pub role: String,
    pub chosen: [Option<usize>; 2],
}

pub struct Plan {
    pub key: String,
    pub choices: [Vec<usize>; 2],
    pub rows: Vec<Pair>,
    pub saved: bool,
    /// 只有明确保存为空的目标才授权忽略来源旋转。目标改名导致查询落空不能视为作者主动清空。
    pub omitted: HashSet<usize>,
    taken: [HashMap<usize, usize>; 2],
}

fn candidates(doc: &AnimationDocument, is_source: bool) -> Vec<usize> {
    let (mut joints, _) = doc.scene_skin();
    if is_source {
        // 纯动作 GLB 可以没有 skin，仍要能指定未被插帧的手、脚等末端。
        if !joints.iter().any(|b| *b) { joints.fill(true); }
        for c in doc.clips.iter().flat_map(|clip| &clip.channels).filter(|c| c.path == "rotation") {
            joints[c.node] = true;
        }
    }
    joints.into_iter().enumerate().filter_map(|(i, joint)| joint.then_some(i)).collect()
}

/// 角色定义、重定向和局部传权共享 SDK 的名称索引。重识别主骨架时保留手指等额外指派。
fn joint_index<'a>(doc: &'a AnimationDocument, nodes: &[usize], reuse: bool) -> Result<(Index, BTreeSet<&'a str>), String> {
    let mut joints = Vec::with_capacity(nodes.len());
    let mut assigned = BTreeSet::new();
    for &i in nodes {
        let role = doc.source_structure().joint_role(i)?
            .filter(|r| reuse || !CORE_JOINTS.contains(r) && !OPTIONAL.contains(r));
        assigned.extend(role);
        joints.push((i, doc.nodes[i].name.as_str(), role));
    }
    Ok((Index::with_roles(joints)?, assigned))
}

/// 权重只需要实际参与的关节，允许非人形和局部蒙皮，缺失影响由传递器在插值时拒绝。
pub fn matched_joints(source: &AnimationDocument, target: &AnimationDocument) -> Result<HashMap<usize, usize>, String> {
    let plan = Plan::build(source, target, true, true)?;
    for (doc, choices) in [source, target].into_iter().zip(&plan.choices) {
        let nodes = &doc.source_structure().json()["nodes"];
        for &i in choices {
            if nodes[i]["name"].as_str().is_none_or(|s| s.trim().is_empty()) && doc.source_structure().joint_role(i)?.is_none() {
                return Err("跨文件传递权重需要为关节命名或指定部位".into());
            }
        }
    }
    let [from, to] = plan.resolve_pairs(false)?;
    Ok(from.into_iter().map(|(role, i)| (i, to[role])).collect())
}

impl Plan {
    /// 单个角色只占用原映射表的右列。作者可先校正不完整的自动识别，提交时再核对必需项。
    pub fn definition(doc: &AnimationDocument, reuse: bool) -> Result<Self, String> {
        let joints = candidates(doc, false);
        if joints.is_empty() { return Err("请打开已蒙皮的目标角色".into()); }
        let (index, assigned) = joint_index(doc, &joints, reuse)?;
        let mut plan = Self { choices: [Vec::new(), joints], rows: Vec::new(), key: String::new(),
            saved: reuse && !assigned.is_empty(), omitted: HashSet::new(), taken: Default::default() };
        let extra = assigned.into_iter().filter(|r| !CORE_JOINTS.contains(r) && !OPTIONAL.contains(r));
        for role in CORE_JOINTS.iter().chain(OPTIONAL).copied().chain(extra) {
            let row = plan.rows.len();
            plan.rows.push(Pair { role: role.to_owned(), chosen: [None, None] });
            plan.assign(row, 1, index.auto.get(role).copied().flatten());
        }
        Ok(plan)
    }

    pub fn joint_definition(&self, doc: &AnimationDocument) -> Result<BTreeMap<usize, String>, String> {
        // 只写手工保留的选择。把留空后按原名识别的关节也写回，会把自动识别意外固化。
        Ok(self.defined_joints(doc)?.into_iter().filter(|(_, node)| self.taken[1].contains_key(node))
            .map(|(role, node)| (node, role.to_owned())).collect())
    }

    pub fn defined_joints(&self, doc: &AnimationDocument) -> Result<HashMap<&str, usize>, String> {
        let mut names = self.resolve_side(1, true)?;
        // 取消显式指派会恢复按骨名识别。对照重开后的真实父链验证，防止用留空绕过错误的自动匹配。
        let unassigned = self.choices[1].iter().copied().filter(|node| !self.taken[1].contains_key(node));
        let automatic = Index::new(unassigned.map(|i| (i, doc.nodes[i].name.as_str())))?;
        for &role in OPTIONAL {
            if let Some(&Some(node)) = automatic.auto.get(role) { names.entry(role).or_insert(node); }
        }
        let core: HashSet<_> = CORE_JOINTS.iter().map(|&role| names[role]).collect();
        // 可选部位允许省略，腿脚交叉或模型转向也不改变左右父链。不能越过另一条肢体的主骨。
        for chain in [
            &["Hips", "Spine", "Spine1", "Spine2", "Neck", "Head"][..],
            &["Spine", "LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand"],
            &["Spine", "RightShoulder", "RightArm", "RightForeArm", "RightHand"],
            &["Hips", "LeftUpLeg", "LeftLeg", "LeftFoot", "LeftToeBase"],
            &["Hips", "RightUpLeg", "RightLeg", "RightFoot", "RightToeBase"],
        ] {
            let mut parent = chain[0];
            for &role in &chain[1..] {
                let Some(&node) = names.get(role) else { continue; };
                let expected = names[parent];
                let found = mapped_parent(&doc.nodes, node, |i| i == expected || core.contains(&i), |_| {});
                if found != Some(expected) {
                    return Err(format!("人形定义中「{role}」应位于「{parent}」的骨链下"));
                }
                parent = role;
            }
        }
        Ok(names)
    }

    pub fn read(source: &AnimationDocument, target: &AnimationDocument) -> Result<Self, String> {
        Self::prepare(source, target, true)
    }

    pub fn prepare(source: &AnimationDocument, target: &AnimationDocument, reuse: bool) -> Result<Self, String> {
        Self::build(source, target, reuse, false)
    }

    fn build(source: &AnimationDocument, target: &AnimationDocument, reuse: bool, strict: bool) -> Result<Self, String> {
        let choices = [candidates(source, true), candidates(target, false)];
        if choices[1].is_empty() { return Err("请打开已蒙皮的目标角色".into()); }
        let key = source.humanoid_key(&choices[0]);
        let saved = if reuse { target.humanoid_profile(&key)? } else { None };
        let indices = [joint_index(source, &choices[0], true)?.0, joint_index(target, &choices[1], true)?.0];
        if strict && saved.is_none() {
            for index in &indices { index.require_unique()?; }
        }
        let others = indices[0].auto.keys()
            .filter(|role| !CORE_JOINTS.contains(&role.as_str())).map(String::as_str).collect::<BTreeSet<_>>();
        let mut rows = Vec::new();
        let mut taken = [HashMap::new(), HashMap::new()];
        let mut omitted = HashSet::new();
        for name in CORE_JOINTS.iter().copied().chain(others) {
            let automatic = indices.each_ref().map(|index| index.auto.get(name).copied().flatten());
            let chosen = match saved.as_ref().and_then(|profile| profile.get(name)) {
                Some(pair) => {
                    let chosen = [0, 1].map(|side| indices[side].raw.get(&pair[side]).copied());
                    if pair[1].is_empty() && let Some(node) = chosen[0] { omitted.insert(node); }
                    chosen
                }
                None => automatic,
            };
            for side in [0, 1] {
                if let Some(index) = chosen[side] {
                    taken[side].insert(index, rows.len());
                }
            }
            rows.push(Pair { role: name.to_owned(), chosen });
        }
        Ok(Self { choices, rows, key, saved: saved.is_some(), omitted, taken })
    }

    pub fn profile(&self, source: &AnimationDocument, target: &AnimationDocument) -> JointProfile {
        self.rows.iter().map(|pair| {
            let names = [0, 1].map(|side| pair.chosen[side]
                .map(|i| [source, target][side].nodes[i].name.clone()).unwrap_or_default());
            (pair.role.clone(), names)
        }).collect()
    }

    /// 改绑一个候选时，清除它在其他部位的占用；必需项不完整时禁止将方案交给预览。
    pub fn assign(&mut self, row: usize, side: usize, selected: Option<usize>) {
        if let Some(previous) = self.rows[row].chosen[side] {
            self.taken[side].remove(&previous);
        }
        if let Some(node) = selected && let Some(previous) = self.taken[side].insert(node, row) {
            self.rows[previous].chosen[side] = None;
        }
        self.rows[row].chosen[side] = selected;
    }

    pub fn resolve(&self) -> Result<[HashMap<&str, usize>; 2], String> {
        self.resolve_pairs(true)
    }

    fn resolve_pairs(&self, require_humanoid: bool) -> Result<[HashMap<&str, usize>; 2], String> {
        let mut source = self.resolve_side(0, require_humanoid)?;
        let mut target = self.resolve_side(1, require_humanoid)?;
        source.retain(|role, _| target.contains_key(role));
        target.retain(|role, _| source.contains_key(role));
        Ok([source, target])
    }

    fn resolve_side(&self, side: usize, require_humanoid: bool) -> Result<HashMap<&str, usize>, String> {
        let mut roles = HashMap::new();
        let mut used = HashSet::new();
        for row in &self.rows {
            let Some(node) = row.chosen[side] else { continue; };
            if !used.insert(node) || roles.insert(row.role.as_str(), node).is_some() {
                return Err(format!("「{}」的关节分配重复，请检查映射", row.role));
            }
        }
        if require_humanoid && let Some(&name) = CORE_JOINTS.iter().find(|&&role| !roles.contains_key(role)) {
            if self.key.is_empty() {
                return Err(format!("角色缺少唯一的「{name}」，请在「人形定义」中指定"));
            }
            let side = if side == 0 { "动作" } else { "角色" };
            return Err(format!("{side}缺少唯一的「{name}」，请在「骨架映射」中指定"));
        }
        Ok(roles)
    }
}
