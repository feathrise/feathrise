//! 骨骼控制器和约束共用动画时间轴的节点选择、数值输入及文档历史。
//! 选取两端、切换类型和修改参数只更改表单，明确添加或应用后才提交到文件会话。

use super::{
    components::{RigAction, RigField},
    data::{RigConstraint, RigEdit, RigKind},
    preview::PreviewRuntime,
    resources::{AnimationEditorState, RigDraft, Session},
    rig,
};
use bevy::prelude::Vec3;
use feathrise_editor_ui::{animation_timeline::short_node_name, localization::EditorLocale};

#[cfg(test)]
mod tests;

impl RigField {
    pub(super) fn spec(self) -> (&'static str, f32, f32, f32, u8) {
        match self {
            Self::Weight => ("约束权重", 0.01, 0., 1., 3),
            Self::Length => ("骨段数", 1., 1., usize::MAX as f32, 0),
            Self::Stiffness => ("刚度", 1., 0., f32::MAX, 3),
            Self::Damping => ("阻尼", 0.1, 0., f32::MAX, 3),
        }
    }

    pub(super) fn value(self, draft: RigDraft) -> Option<f32> {
        use RigKind::*;
        match (self, draft.kind) {
            (Self::Weight, _) => Some(draft.weight),
            (Self::Length, ChainIk { length } | Twist { length, .. }) => Some(length as f32),
            (Self::Stiffness, Spring { stiffness, .. }) => Some(stiffness),
            (Self::Damping, Spring { damping, .. }) => Some(damping),
            _ => None,
        }
    }
}

fn current(session: &Session) -> RigDraft {
    let controls = &session.rig_controls;
    if let Some(draft) = controls.draft { return draft; }
    let list = &session.document.rig().constraints;
    let index = controls.index.min(list.len().saturating_sub(1));
    if let Some(c) = list.get(index) {
        RigDraft { index: Some(index), node: Some(c.node), target: Some(c.target),
            enabled: c.enabled, weight: c.weight, kind: c.kind }
    } else {
        RigDraft { index: None, node: session.selected_node, target: None, enabled: true,
            weight: 1., kind: RigKind::TwoBoneIk { pole: None } }
    }
}

pub(super) fn numeric(state: &mut AnimationEditorState, field: RigField, value: f32) {
    use RigKind::*;
    if !value.is_finite() || rig::writable(state).is_err() { return; }
    let Some(session) = state.current_mut().filter(|s| s.show_skeleton_tools && s.rig_controls.open) else { return; };
    let mut draft = current(session);
    match (field, &mut draft.kind) {
        (RigField::Weight, _) => draft.weight = value.clamp(0., 1.),
        (RigField::Length, ChainIk { length } | Twist { length, .. }) => *length = value.round().max(1.) as usize,
        (RigField::Stiffness, Spring { stiffness, .. }) if value > 0. => *stiffness = value,
        (RigField::Damping, Spring { damping, .. }) if value >= 0. => *damping = value,
        _ => return,
    }
    session.rig_controls.draft = Some(draft);
    state.changed();
}

fn constraint(d: RigDraft) -> Option<RigConstraint> {
    Some(RigConstraint { node: d.node?, target: d.target?, enabled: d.enabled, weight: d.weight, kind: d.kind })
}

#[derive(Clone, Copy)]
pub(super) struct Panel<'a> {
    session: &'a Session,
    draft: RigDraft,
    writable: bool,
}

impl<'a> Panel<'a> {
    pub(super) fn open(state: &'a AnimationEditorState) -> Option<Self> {
        let session = state.current().filter(|s| s.show_skeleton_tools && s.rig_controls.open)?;
        Some(Self { session, draft: current(session), writable: rig::writable(state).is_ok() })
    }

    pub(super) fn value(self, field: RigField) -> Option<f32> {
        field.value(self.draft)
    }

    pub(super) fn writable(self) -> bool { self.writable }

    pub(super) fn visible(self, op: RigAction) -> bool {
        use RigAction::*;
        match op {
            SetPole | ClearPole => matches!(self.draft.kind, RigKind::TwoBoneIk { .. }),
            Axis => matches!(self.draft.kind, RigKind::Aim { .. } | RigKind::Twist { .. }),
            Translation | Rotation | Scale => matches!(self.draft.kind, RigKind::Copy { .. }),
            Apply | Remove | Reset => self.draft.index.is_some(),
            _ => true,
        }
    }

    pub(super) fn selected(self, op: RigAction) -> bool {
        use RigAction::*;
        match (op, self.draft.kind) {
            (Enabled, _) => self.draft.enabled,
            (Translation, RigKind::Copy { translation, .. }) => translation,
            (Rotation, RigKind::Copy { rotation, .. }) => rotation,
            (Scale, RigKind::Copy { scale, .. }) => scale,
            _ => false,
        }
    }

    fn original(self) -> Option<RigConstraint> {
        self.session.document.rig().constraints.get(self.draft.index?).copied()
    }

    /// 界面使能和释放时二次核对共用这一套规则。完整依赖图、循环和链长由后台写入事务检查。
    pub(super) fn enabled(self, op: RigAction) -> bool {
        use RigAction::*;
        let count = self.session.document.rig().constraints.len();
        let d = self.draft;
        if !self.visible(op) { return false; }
        match op {
            Previous => d.index.is_some_and(|i| i > 0),
            Next => d.index.is_some_and(|i| i + 1 < count),
            _ if !self.writable => false,
            SetNode | Controller | SetTarget | SetPole =>
                self.session.selected_node.is_some_and(|i| self.session.document.can_animate_node(i)),
            ClearPole => matches!(d.kind, RigKind::TwoBoneIk { pole: Some(_) }),
            Add | Apply => (op == Add || d.index.is_some()) && constraint(d).is_some_and(|c|
                c.node != c.target && Some(c) != self.original()
                && !matches!(c.kind, RigKind::Copy { translation: false, rotation: false, scale: false })),
            Reset => self.original() != constraint(d),
            Bake => count > 0 && constraint(d) == self.original(),
            _ => true,
        }
    }

    pub(super) fn summary(self, locale: EditorLocale) -> String {
        let document = &self.session.document;
        let d = self.draft;
        let name = |index: Option<usize>| index.and_then(|i| document.nodes.get(i))
            .map_or("—", |n| short_node_name(&n.name));
        let index = match d.index {
            Some(i) => format!("{}/{}{}", i + 1, document.rig().constraints.len(),
                if self.original() == constraint(d) { "" } else { "*" }),
            None => locale.editor_label("新约束").into(),
        };
        let mut summary = format!("{index}  {} ← {}", name(d.node), name(d.target));
        if let RigKind::TwoBoneIk { pole: Some(pole) } = d.kind {
            summary.push_str(&format!(" · {} {}", locale.editor_label("极向"), name(Some(pole))));
        }
        if document.rig_is_baked(self.session.clip) {
            summary.push_str(&format!(" · {}", locale.editor_label("已烘焙")));
        }
        summary
    }

    pub(super) fn label(self, op: RigAction, locale: EditorLocale) -> String {
        use RigAction::*;
        use RigKind::*;
        let d = self.draft;
        locale.editor_label(match op {
            Controller => "创建控制器",
            SetNode => "设为受控骨", SetTarget => "设为目标", SetPole => "设为极向", ClearPole => "清除极向",
            Translation => "复制位置", Rotation => "复制旋转", Scale => "复制缩放",
            Add => "添加约束", Apply => "应用修改", Reset => "还原设置", Remove => "删除约束", Bake => "烘焙新动作",
            Kind => {
                let kind = match d.kind {
                    TwoBoneIk { .. } => "双骨 IK", Parent => "父子跟随", Copy { .. } => "复制变换",
                    Aim { .. } => "朝向", ChainIk { .. } => "多节 IK", Twist { .. } => "扭转分配",
                    Spring { .. } => "弹簧",
                };
                return format!("{} ›", locale.editor_label(kind));
            }
            Enabled if matches!(d.kind, TwoBoneIk { .. } | ChainIk { .. }) =>
                return if d.enabled { "IK" } else { "FK" }.into(),
            Enabled => if d.enabled { "启用中" } else { "已停用" },
            Axis => {
                let (Aim { axis } | Twist { axis, .. }) = d.kind else { return String::new(); };
                let value = AXES.iter().position(|&v| v == axis).map_or_else(
                    || format!("{axis:.2}"), |i| ["+X", "+Y", "+Z", "−X", "−Y", "−Z"][i].to_owned());
                return format!("{} {value}", locale.editor_label("局部轴"));
            }
            _ => return String::new(),
        }).into()
    }
}

const AXES: [Vec3; 6] = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z];

fn next_kind(kind: RigKind) -> RigKind {
    use RigKind::*;
    match kind {
        TwoBoneIk { .. } => Parent,
        Parent => Copy { translation: true, rotation: true, scale: true },
        Copy { .. } => Aim { axis: Vec3::Y },
        Aim { .. } => ChainIk { length: 3 },
        ChainIk { .. } => Twist { length: 2, axis: Vec3::Y },
        Twist { .. } => Spring { stiffness: 100., damping: 16. },
        Spring { .. } => TwoBoneIk { pole: None },
    }
}

pub(super) fn operate(state: &mut AnimationEditorState, op: RigAction, name: &str,
    runtime: Option<&PreviewRuntime>) -> Result<(), String> {
    use RigAction::*;
    use RigKind::*;
    if state.busy() || !state.editable() || state.retargeting() || !state.visible() { return Ok(()); }
    if op == Toggle {
        let Some(session) = state.current_mut().filter(|s| s.show_skeleton_tools) else { return Ok(()); };
        session.rig_controls.open = !session.rig_controls.open;
        if session.rig_controls.open {
            session.show_joint_limit = false;
            session.show_pose_library = false;
            session.rig_controls.draft = Some(current(session));
            state.status = "在视口或时间轴选骨，分别设为受控骨和目标，再添加约束。修改已有约束后点击应用修改".into();
        }
        state.changed();
        return Ok(());
    }
    let Some(panel) = Panel::open(state).filter(|p| p.enabled(op)) else { return Ok(()); };
    let mut draft = panel.draft;
    let selected = panel.session.selected_node;
    match op {
        Previous | Next | Reset => {
            let index = draft.index.expect("已核对相邻约束");
            let controls = &mut state.current_mut().unwrap().rig_controls;
            controls.index = match op { Next => index + 1, Previous => index - 1, _ => index };
            controls.draft = None;
        }
        Controller => {
            let translation = runtime.and_then(|r| rig::controller_position(state, r)).ok_or("请等当前帧姿势显示后再创建控制器")?;
            let name = if name.trim().is_empty() { format!("Control_{}", panel.session.document.nodes.len()) }
                else { name.trim().to_owned() };
            state.current_mut().unwrap().rig_controls.draft = Some(draft);
            return rig::request(state, RigEdit::AddController { name, translation });
        }
        Add | Apply | Remove => {
            let index = panel.session.document.rig().constraints.len();
            let edit = if op == Remove {
                RigEdit::Remove { index: draft.index.expect("已选约束") }
            } else {
                let constraint = constraint(draft).expect("已核对受控端和目标");
                if op == Add { RigEdit::Add(constraint) }
                else { RigEdit::Replace { index: draft.index.expect("已选约束"), constraint } }
            };
            rig::request(state, edit)?;
            // 结构事务失败时仍回显原表单及其索引。新文档采用后再选中末尾的新约束。
            if op == Add { state.current_mut().unwrap().rig_controls.index = index; }
            return Ok(());
        }
        Bake => return rig::bake(state, super::types::BakeTarget::Rig),
        _ => {
            match (op, &mut draft.kind) {
                (SetNode, _) => draft.node = selected,
                (SetTarget, _) => draft.target = selected,
                (SetPole, TwoBoneIk { pole }) => *pole = selected,
                (ClearPole, TwoBoneIk { pole }) => *pole = None,
                (Kind, kind) => *kind = next_kind(*kind),
                (Enabled, _) => draft.enabled = !draft.enabled,
                (Translation, Copy { translation, .. }) => *translation = !*translation,
                (Rotation, Copy { rotation, .. }) => *rotation = !*rotation,
                (Scale, Copy { scale, .. }) => *scale = !*scale,
                (Axis, Aim { axis } | Twist { axis, .. }) => {
                    let next = AXES.iter().position(|v| v == axis).map_or(0, |i| (i + 1) % AXES.len());
                    *axis = AXES[next];
                }
                _ => return Ok(()),
            }
            state.current_mut().unwrap().rig_controls.draft = Some(draft);
        }
    }
    state.changed();
    Ok(())
}
