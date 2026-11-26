//! 对已冻结的控制器修订执行一笔作者操作，保持连线和参数引用以稳定 ID 为准。

use feathrise_scene::character_animation::{
    ClipRef, Condition, ConditionTest, ControllerDefinition, LayerKind, Mask, Parameter, State,
    Transition, Value,
};

pub(super) enum Edit {
    Template,
    AddState(LayerKind, String, [f32; 2]),
    RemoveState(LayerKind, String),
    Initial(LayerKind, String),
    State(LayerKind, String, String, bool, Mask),
    Position(LayerKind, String, [f32; 2]),
    Clip(LayerKind, String, Option<ClipRef>),
    Connect(LayerKind, String, String, String),
    RemoveEdge(LayerKind, String),
    Edge(LayerKind, String, f32, bool, Vec<(usize, f32)>),
    Priority(LayerKind, String, bool),
    Condition(LayerKind, String, ConditionEdit),
    AddParameter(String),
    Parameter(String, String, Value),
    RemoveParameter(String),
    PreviewModel(String),
    UpperBody(String),
}

pub(super) enum ConditionEdit {
    Add,
    Remove(usize),
    NextParameter(usize),
    NextTest(usize),
}

fn next_test(test: &ConditionTest, value: &Value) -> ConditionTest {
    match value {
        Value::Bool(_) => ConditionTest::Bool(!matches!(test, ConditionTest::Bool(true))),
        Value::Float(default) => match test {
            ConditionTest::Greater(n) => ConditionTest::Less(*n),
            _ => ConditionTest::Greater(*default),
        },
        Value::Trigger => ConditionTest::Triggered,
    }
}

impl Edit {
    pub(super) fn apply(self, doc: &mut ControllerDefinition) -> Result<(), String> {
        macro_rules! layer {
            ($kind:expr) => {
                doc.layers.iter_mut().find(|layer| layer.kind == $kind).ok_or("播放层已不存在")?
            };
        }
        macro_rules! state {
            ($kind:expr, $id:expr) => {
                layer!($kind).states.iter_mut().find(|state| state.id == $id).ok_or("状态已不存在")?
            };
        }
        macro_rules! edge {
            ($kind:expr, $id:expr) => {
                layer!($kind).transitions.iter_mut().find(|edge| edge.id == $id).ok_or("过渡已不存在")?
            };
        }
        match self {
            Self::Template => {
                // 模板仅用于尚未配置的文件，避免误覆盖已有动作与连线。
                let blank = doc.layers.iter().all(|layer| {
                    layer.states.len() <= 1 && layer.transitions.is_empty()
                        && layer.states.iter().all(|state| state.clip.is_none())
                }) && doc.parameters.is_empty();
                if !blank { return Err("模板可应用于空白控制器；已有配置请新建文件".into()); }
                let model = doc.preview_model.clone();
                *doc = ControllerDefinition::humanoid_template();
                doc.preview_model = model;
            }
            Self::AddState(kind, id, position) => {
                let layer = layer!(kind);
                layer.states.push(State {
                    name: "新状态".into(), id, position, clip: None,
                    looping: kind == LayerKind::Movement, mask: Mask::FullBody,
                });
            }
            Self::RemoveState(kind, id) => {
                let layer = layer!(kind);
                if layer.states.len() == 1 { return Err("每层至少需要一个默认状态".into()); }
                layer.states.retain(|state| state.id != id);
                layer.transitions.retain(|edge| edge.from != id && edge.to != id);
                if layer.initial == id { layer.initial = layer.states[0].id.clone(); }
            }
            Self::Initial(kind, id) => {
                let layer = layer!(kind);
                if !layer.states.iter().any(|state| state.id == id) { return Err("状态已不存在".into()); }
                layer.initial = id;
            }
            Self::State(kind, id, name, looping, mask) => {
                let state = state!(kind, id);
                state.name = name;
                state.looping = looping;
                state.mask = mask;
            }
            Self::Position(kind, id, position) => state!(kind, id).position = position,
            Self::Clip(kind, id, clip) => state!(kind, id).clip = clip,
            Self::Connect(kind, id, from, to) => {
                let layer = layer!(kind);
                if from == to { return Err("请选择另一状态作为目标".into()); }
                if layer.transitions.iter().any(|edge| edge.from == from && edge.to == to) {
                    return Err("这两个状态之间已有同方向连线".into());
                }
                // 新边先带一条待配置的布尔前提，避免刚拉线就强制进入目标。
                let parameter = if let Some(parameter) = doc.parameters.iter().find(|p| {
                    p.name == "过渡开关" && p.default == Value::Bool(false)
                }) {
                    parameter.id.clone()
                } else {
                    let parameter = format!("parameter_{}", bevy::asset::uuid::Uuid::new_v4().simple());
                    doc.parameters.push(Parameter { id: parameter.clone(), name: "过渡开关".into(), default: Value::Bool(false) });
                    parameter
                };
                layer!(kind).transitions.push(Transition {
                    id, from, to, conditions: vec![Condition { parameter, test: ConditionTest::Bool(true) }],
                    blend_seconds: 0.15, exit_on_finish: false,
                });
            }
            Self::RemoveEdge(kind, id) => layer!(kind).transitions.retain(|edge| edge.id != id),
            Self::Edge(kind, id, mix, exit, thresholds) => {
                let edge = edge!(kind, id);
                edge.blend_seconds = mix;
                edge.exit_on_finish = exit;
                for (i, value) in thresholds {
                    let condition = edge.conditions.get_mut(i).ok_or("条件已不存在")?;
                    match &mut condition.test {
                        ConditionTest::Greater(n) | ConditionTest::Less(n) => *n = value,
                        _ => return Err("条件类型已更改".into()),
                    }
                }
            }
            Self::Priority(kind, id, earlier) => {
                let edges = &mut layer!(kind).transitions;
                let index = edges.iter().position(|edge| edge.id == id).ok_or("过渡已不存在")?;
                let same_source = |i: &usize| edges[*i].from == edges[index].from;
                let other = if earlier {
                    (0..index).rev().find(same_source)
                } else {
                    (index + 1..edges.len()).find(same_source)
                };
                if let Some(other) = other { edges.swap(index, other); }
            }
            Self::Condition(kind, id, action) => {
                let params = &doc.parameters;
                let edge = doc.layers.iter_mut().find(|layer| layer.kind == kind)
                    .and_then(|layer| layer.transitions.iter_mut().find(|edge| edge.id == id))
                    .ok_or("过渡已不存在")?;
                match action {
                    ConditionEdit::Add => {
                        let parameter = params.first().ok_or("请先新建一个参数")?;
                        edge.conditions.push(Condition { parameter: parameter.id.clone(), test: next_test(&ConditionTest::Triggered, &parameter.default) });
                    }
                    ConditionEdit::Remove(i) => {
                        if i < edge.conditions.len() { edge.conditions.remove(i); }
                    }
                    ConditionEdit::NextParameter(i) => {
                        let condition = edge.conditions.get_mut(i).ok_or("条件已不存在")?;
                        let next = params.iter().position(|parameter| parameter.id == condition.parameter)
                            .map_or(0, |index| (index + 1) % params.len());
                        let parameter = params.get(next).ok_or("请先新建一个参数")?;
                        condition.parameter = parameter.id.clone();
                        condition.test = next_test(&ConditionTest::Triggered, &parameter.default);
                    }
                    ConditionEdit::NextTest(i) => {
                        let condition = edge.conditions.get_mut(i).ok_or("条件已不存在")?;
                        let parameter = params.iter().find(|parameter| parameter.id == condition.parameter).ok_or("参数已不存在")?;
                        condition.test = next_test(&condition.test, &parameter.default);
                    }
                }
            }
            Self::AddParameter(id) => doc.parameters.push(Parameter {
                id, name: "新参数".into(), default: Value::Bool(false),
            }),
            Self::Parameter(id, name, value) => {
                let parameter = doc.parameters.iter_mut().find(|p| p.id == id).ok_or("参数已不存在")?;
                parameter.name = name;
                parameter.default = value;
            }
            Self::RemoveParameter(id) => {
                if doc.layers.iter().flat_map(|layer| &layer.transitions)
                    .any(|edge| edge.conditions.iter().any(|condition| condition.parameter == id))
                {
                    return Err("仍有连线条件引用该参数，请先移除引用".into());
                }
                doc.parameters.retain(|parameter| parameter.id != id);
            }
            Self::PreviewModel(path) => doc.preview_model = Some(path),
            Self::UpperBody(name) => doc.upper_body_root = (!name.is_empty()).then_some(name),
        }
        Ok(())
    }
}
