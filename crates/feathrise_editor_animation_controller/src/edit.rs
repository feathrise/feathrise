//! 将已确认的弹框草稿变成一笔文档修订；状态、规则、引用和入口一起校验。

use super::types::{BlendMode, GroupDraft, RuleDraft, StateDraft};
use feathrise_character::character_animation::{
    BlendSpace, Condition, ControllerDefinition, DirectionAxis, FootMarkers, FootSync,
    Layer, LayerKind, Parameter, State, StateGroup, Transition, Value,
};

pub(super) enum Edit {
    State(StateDraft),
    Group(GroupDraft),
    RemoveGroup(LayerKind, String),
    MoveGroup(LayerKind, String, bool),
    Rule(RuleDraft),
    RemoveState(LayerKind, String),
    RemoveEdge(LayerKind, String),
    Retarget(LayerKind, String, Vec<String>),
    PreviewModel(String),
}

fn loses_all_links(edge: &Transition, id: &str) -> bool {
    edge.from == id || matches!(edge.targets.as_slice(), [target] if target == id)
}

impl GroupDraft {
    fn blend_space(&self, doc: &mut ControllerDefinition) -> Result<Option<BlendSpace>, String> {
        if self.mode == BlendMode::Fixed { return Ok(None); }
        // 两轴与规则在同一笔后台事务中创建；现有参数保留默认值，类型和样本合法性由 SDK 统一检查。
        let mut parameter = |id: &str| -> Result<String, String> {
            if id.trim().is_empty() { return Err("请输入混合空间的浮点参数 ID".into()); }
            if !doc.parameters.iter().any(|p| p.id == id) {
                doc.parameters.push(Parameter { id: id.into(), name: id.into(), default: Value::Float(0.) });
            }
            Ok(id.into())
        };
        let speed = parameter(&self.parameter)?;
        let thresholds = self.members.iter().map(|m| m.threshold.parse::<f32>()
            .map_err(|_| "请输入有效的采样阈值")).collect::<Result<_, _>>()?;
        let direction = if self.mode == BlendMode::Directional {
            let degrees = self.members.iter().map(|m| m.degrees.parse::<f32>()
                .map_err(|_| "请输入有效的方向角度")).collect::<Result<_, _>>()?;
            Some(DirectionAxis { parameter: parameter(&self.direction_parameter)?, degrees })
        } else { None };
        let group = self.sync_group.as_str();
        let sync = if group.trim().is_empty() {
            if self.members.iter().any(|m| !m.left_foot.is_empty() || !m.right_foot.is_empty()) {
                return Err("已填写落脚标记，请指定同步组或清空标记".into());
            }
            None
        } else {
            // 留空的一对表示该成员独立计时，待机等非步态片段不必伪造左右脚事件。
            let markers = self.members.iter().map(|m| match (m.left_foot.as_str(), m.right_foot.as_str()) {
                ("", "") => Ok(None),
                (left, right) => match (left.parse::<f32>(), right.parse::<f32>()) {
                    (Ok(left), Ok(right)) => Ok(Some(FootMarkers { left, right })),
                    _ => Err(format!("成员 {} 需同时填写左右落脚相位，或同时留空", m.member.state)),
                },
            }).collect::<Result<_, _>>()?;
            Some(FootSync { group: group.into(), markers })
        };
        Ok(Some(BlendSpace { parameter: speed, thresholds, direction, sync }))
    }
}

impl Edit {
    pub(super) fn apply(self, doc: &mut ControllerDefinition) -> Result<(), String> {
        match self {
            Self::Group(draft) => {
                if draft.name.trim().is_empty() { return Err("请输入混合规则名称".into()); }
                draft.graph.apply(doc)?;
                let blend_space = draft.blend_space(doc)?;
                let group = StateGroup { id: draft.id.clone(), name: draft.name, layer: draft.kind,
                    members: draft.members.into_iter().map(|member| member.member).collect(), blend_space };
                if draft.existing {
                    *doc.groups.iter_mut().find(|group| group.layer == draft.kind && group.id == draft.id)
                        .ok_or("混合规则已不存在")? = group;
                } else { doc.groups.push(group); }
                // 新规则不设置入口，旧控制器的原组入口与骨骼根保留精确身份。
                doc.upper_body_root = (!draft.upper_body_root.trim().is_empty()).then_some(draft.upper_body_root);
            }
            Self::MoveGroup(kind, id, up) => {
                let index = doc.groups.iter().position(|rule| rule.layer == kind && rule.id == id).ok_or("混合规则已不存在")?;
                let target = if up { index.saturating_sub(1) } else { (index + 1).min(doc.groups.len() - 1) };
                doc.groups.swap(index, target);
            }
            Self::RemoveGroup(kind, id) => {
                for graph in &mut doc.blend_graphs {
                    // 删除使用者只解除这条绑定，保留共享图和其他规则。
                    graph.bindings.retain(|b| b.layer != kind || b.rule != id);
                }
                doc.groups.retain(|group| group.layer != kind || group.id != id);
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == kind).ok_or("状态层已不存在")?;
                layer.transitions.retain_mut(|edge| {
                    if loses_all_links(edge, &id) { return false; }
                    edge.targets.retain(|target| *target != id);
                    true
                });
                if layer.initial == id { layer.initial.clear(); }
            }
            Self::State(draft) => {
                if draft.name.trim().is_empty() { return Err("请输入状态名称".into()); }
                if !draft.existing && !doc.layers.iter().any(|layer| layer.kind == draft.kind) {
                    // 新状态统一放入主体轨；旧分层文档继续编辑原轨。
                    if draft.kind == LayerKind::Movement { return Err("原播放轨已不存在".into()); }
                    doc.layers.push(Layer { kind: draft.kind, initial: String::new(), states: Vec::new(), transitions: Vec::new() });
                }
                // 局部范围共用同一根骨骼，空值让运行时自动识别人形脊柱。
                doc.upper_body_root = (!draft.upper_body_root.trim().is_empty()).then(|| draft.upper_body_root.trim().to_owned());
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == draft.kind).ok_or("状态已不存在")?;
                if draft.existing {
                    let state = layer.states.iter_mut().find(|state| state.id == draft.id).ok_or("状态已不存在")?;
                    state.name = draft.name.trim().to_owned();
                    state.clip = draft.clip;
                    state.looping = draft.looping;
                    state.mask = draft.mask;
                } else {
                    if layer.states.iter().any(|state| state.id == draft.id) { return Err("状态身份已存在".into()); }
                    layer.states.push(State { id: draft.id.clone(), name: draft.name.trim().to_owned(), clip: draft.clip,
                        looping: draft.looping, mask: draft.mask, position: [0., 0.] });
                }
                if draft.initial { layer.initial = draft.id; }
                else if layer.initial == draft.id { layer.initial.clear(); }
            }
            Self::Rule(draft) => {
                let seconds = if draft.blend { draft.seconds.parse::<f32>().map_err(|_| "请输入有效的混合时长")? } else { 0. };
                if !seconds.is_finite() || seconds < 0. { return Err("混合时长必须是不小于零的有限数字".into()); }
                if doc.target_name(draft.kind, &draft.from).is_none() { return Err("源目标已不存在".into()); }
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == draft.kind).ok_or("源目标已不存在")?;
                if draft.existing {
                    let edge = layer.transitions.iter_mut().find(|edge| edge.id == draft.id).ok_or("规则已不存在")?;
                    // 编辑条件和方案不会重建规则，也不会丢掉目标或求值顺序。
                    edge.conditions = draft.conditions;
                    edge.blend_seconds = seconds;
                    edge.exit_on_finish = draft.exit_on_finish;
                } else {
                    layer.transitions.push(Transition { id: draft.id, from: draft.from, targets: Vec::new(),
                        conditions: draft.conditions, blend_seconds: seconds, exit_on_finish: draft.exit_on_finish });
                }
            }
            Self::RemoveState(kind, id) => {
                if let Some(graph) = doc.blend_graphs.iter().find(|graph| graph.mentions(kind, &id)) {
                    return Err(format!("混合图「{}」仍引用此状态，请先调整对应节点", graph.name));
                }
                if doc.groups.iter().any(|group| group.members.iter().any(|member| member.layer == kind && member.state == id)) {
                    return Err("混合规则仍引用此状态，请先移除规则中的成员".into());
                }
                // 保留其他规则的条件含义，不能悄悄删除条件而放开本来受限的切换。
                if doc.layers.iter().any(|layer| layer.transitions.iter().any(|edge| {
                    (layer.kind != kind || !loses_all_links(edge, &id))
                        && edge.conditions.iter().any(|condition| matches!(condition,
                            Condition::State { layer, state, .. } if *layer == kind && *state == id))
                })) { return Err("其他规则的条件仍引用此状态，请先调整相关条件".into()); }
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == kind).ok_or("状态已不存在")?;
                layer.states.retain(|state| state.id != id);
                // 一条规则的其余目标仍可达，删除其中一个目标只去掉相应连接。
                layer.transitions.retain_mut(|edge| {
                    if loses_all_links(edge, &id) { return false; }
                    edge.targets.retain(|target| *target != id);
                    true
                });
                if layer.initial == id { layer.initial.clear(); }
                if layer.states.is_empty() { doc.layers.retain(|layer| layer.kind != kind); }
            }
            Self::RemoveEdge(kind, id) => {
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == kind).ok_or("规则已不存在")?;
                layer.transitions.retain(|edge| edge.id != id);
            }
            Self::Retarget(kind, id, targets) => {
                let layer = doc.layers.iter_mut().find(|layer| layer.kind == kind).ok_or("规则已不存在")?;
                let edge = layer.transitions.iter_mut().find(|edge| edge.id == id).ok_or("规则已不存在")?;
                edge.targets = targets;
            }
            Self::PreviewModel(path) => doc.preview_model = Some(path),
        }
        doc.validate()
    }
}
