//! 属性页、角色试播和整批适配共用的骨架对应表。左右列保存各自文档的节点号，绝不跨文件复用序号。
use crate::data::AnimationDocument;
use super::{joints::Index, JointProfile};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const CORE_JOINTS: &[&str] = &[
    "Hips", "Spine", "Head",
    "LeftArm", "LeftForeArm", "LeftHand", "RightArm", "RightForeArm", "RightHand",
    "LeftUpLeg", "LeftLeg", "LeftFoot", "RightUpLeg", "RightLeg", "RightFoot",
];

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

/// 权重只需要实际参与的关节，允许非人形和局部蒙皮，缺失影响由传递器在插值时拒绝。
pub fn matched_joints(source: &AnimationDocument, target: &AnimationDocument) -> Result<HashMap<usize, usize>, String> {
    let plan = Plan::build(source, target, true, true)?;
    for (doc, choices) in [source, target].into_iter().zip(&plan.choices) {
        let nodes = &doc.source_structure().json()["nodes"];
        if choices.iter().any(|&i| nodes[i]["name"].as_str().is_none_or(|s| s.trim().is_empty())) {
            return Err("跨文件传递权重需要为关节命名".into());
        }
    }
    let [from, to] = plan.resolve_pairs(false)?;
    Ok(from.into_iter().map(|(role, i)| (i, to[role])).collect())
}

impl Plan {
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
        let index = |doc: &AnimationDocument, nodes: &[usize]| Index::new(
            nodes.iter().map(|&i| (i, doc.nodes[i].name.as_str())));
        let indices = [index(source, &choices[0])?, index(target, &choices[1])?];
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
        let mut maps = [HashMap::new(), HashMap::new()];
        let mut used = [HashSet::new(), HashSet::new()];
        for row in &self.rows {
            let [Some(source), Some(target)] = row.chosen else {
                if require_humanoid && CORE_JOINTS.contains(&row.role.as_str()) {
                    let side = if row.chosen[0].is_none() { "动作" } else { "角色" };
                    return Err(format!("{side}缺少唯一的「{}」，请在「骨架映射」中指定", row.role));
                }
                continue;
            };
            for (side, index) in [source, target].into_iter().enumerate() {
                if !used[side].insert(index) {
                    return Err(format!("「{}」与其他部位共用关节，请检查映射", row.role));
                }
                maps[side].insert(row.role.as_str(), index);
            }
        }
        Ok(maps)
    }
}
