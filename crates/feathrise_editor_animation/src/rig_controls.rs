//! 骨骼控制器和约束共用动画时间轴的节点选择、数值输入及文档历史。
//! 选取两端、切换类型和修改参数只更改表单，明确添加或应用后才提交到文件会话。

use super::{
    components::{RigAction, RigField},
    data::{BodyCollider, RigConstraint, RigEdit, RigKind},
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
            Self::Radius => ("碰撞半径", 0.01, 0., f32::MAX, 5),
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
    if session.rig_controls.editing_colliders {
        if field != RigField::Radius || value <= 0. { return; }
        let Some(body) = collider(session) else { return; };
        session.rig_controls.collider_draft = Some(BodyCollider { radius: value, ..body });
        state.changed();
        return;
    }
    let mut draft = current(session);
    match (field, &mut draft.kind) {
        (RigField::Weight, _) => draft.weight = value.clamp(0., 1.),
        (RigField::Length, ChainIk { length } | Twist { length, .. }) => *length = value.round().max(1.) as usize,
        (RigField::Stiffness, Spring { stiffness, .. }) if value > 0. => *stiffness = value,
        (RigField::Damping, Spring { damping, .. }) if value >= 0. => *damping = value,
        _ => return,
    }
    edit_constraint(session, draft);
    state.changed();
}

fn edit_constraint(session: &mut Session, draft: RigDraft) {
    session.rig_controls.draft = Some(draft);
    session.rig_controls.new_constraint_edited = draft.index.is_none();
}

fn collider(session: &Session) -> Option<BodyCollider> {
    let controls = &session.rig_controls;
    controls.collider_draft.or_else(|| session.document.rig().colliders.get(controls.collider_index).copied())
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
        if self.session.rig_controls.editing_colliders {
            return match field {
                RigField::Radius => collider(self.session).map(|c| c.radius),
                _ => None,
            };
        }
        field.value(self.draft)
    }

    pub(super) fn writable(self) -> bool { self.writable }

    pub(super) fn visible(self, op: RigAction) -> bool {
        use RigAction::*;
        if self.session.rig_controls.editing_colliders {
            return match op {
                Colliders | Previous | Next | SetNode | SetTarget | Add => true,
                ClearEnd => collider(self.session).is_some_and(|c| c.end.is_some()),
                Apply | Remove => self.row().0.is_some(),
                Reset => collider(self.session).is_some(),
                _ => false,
            };
        }
        match op {
            ClearEnd => false,
            SetPole | ClearPole => matches!(self.draft.kind, RigKind::TwoBoneIk { .. }),
            Axis => matches!(self.draft.kind, RigKind::Aim { .. } | RigKind::Twist { .. }),
            Translation | Rotation | Scale => matches!(self.draft.kind, RigKind::Copy { .. }),
            Apply | Remove => self.draft.index.is_some(),
            Reset => self.draft.index.is_some() || self.constraint_changed(),
            _ => true,
        }
    }

    pub(super) fn selected(self, op: RigAction) -> bool {
        use RigAction::*;
        match (op, self.draft.kind) {
            (Colliders, _) => self.session.rig_controls.editing_colliders,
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

    fn body_changed(self) -> bool {
        let controls = &self.session.rig_controls;
        controls.collider_draft.is_some_and(|body|
            self.session.document.rig().colliders.get(controls.collider_index) != Some(&body))
    }

    fn constraint_changed(self) -> bool {
        self.session.rig_controls.new_constraint_edited || self.original() != constraint(self.draft)
    }

    // 结构采用会按新文档重建两份表单。切换、选骨和还原仍可用，只保护会丢失隐藏草稿的提交。
    fn hidden_changes(self) -> bool {
        if self.session.rig_controls.editing_colliders { self.constraint_changed() } else { self.body_changed() }
    }

    fn hint(self) -> &'static str {
        if self.hidden_changes() {
            "另一栏有未应用的设置，请切回后先添加、应用或还原"
        } else if self.session.rig_controls.editing_colliders {
            "所有弹簧共用身体碰撞体。选骨设为球心，再设终点可改为胶囊。半径使用模型单位"
        } else {
            "在视口或时间轴选骨，分别设为受控骨和目标，再添加约束。修改已有约束后点击应用修改"
        }
    }

    /// 两种记录共用同一组导航和历史按钮，行号和未提交标记各自跟随本标签的草稿。
    fn row(self) -> (Option<usize>, usize, bool) {
        let controls = &self.session.rig_controls;
        let rig = self.session.document.rig();
        if controls.editing_colliders {
            let original = rig.colliders.get(controls.collider_index).copied();
            (original.map(|_| controls.collider_index), rig.colliders.len(), self.body_changed())
        } else {
            (self.draft.index, rig.constraints.len(), self.constraint_changed())
        }
    }

    /// 界面使能和释放时二次核对共用这一套规则。完整依赖图、循环和链长由后台写入事务检查。
    pub(super) fn enabled(self, op: RigAction) -> bool {
        use RigAction::*;
        let (index, count, changed) = self.row();
        let d = self.draft;
        if !self.visible(op) { return false; }
        let editing_body = self.session.rig_controls.editing_colliders;
        match op {
            Previous => index.is_some_and(|i| i > 0),
            Next => index.is_some_and(|i| i + 1 < count),
            Colliders => true,
            _ if !self.writable => false,
            Add | Apply | Remove | Controller | Bake if self.hidden_changes() => false,
            SetNode | Controller | SetTarget | SetPole => {
                let Some(i) = self.session.selected_node.filter(|&i| self.session.document.can_animate_node(i))
                    else { return false; };
                if !editing_body { return true; }
                match op {
                    SetNode => collider(self.session).is_none_or(|c| c.end != Some(i)),
                    SetTarget => collider(self.session).is_some_and(|c| c.start != i),
                    _ => false,
                }
            }
            Add | Apply if editing_body => changed && collider(self.session).is_some(),
            ClearPole => matches!(d.kind, RigKind::TwoBoneIk { pole: Some(_) }),
            Add | Apply => (op == Add || d.index.is_some()) && constraint(d).is_some_and(|c|
                c.node != c.target && Some(c) != self.original()
                && !matches!(c.kind, RigKind::Copy { translation: false, rotation: false, scale: false })),
            Reset => changed,
            Bake => count > 0 && !changed,
            _ => true,
        }
    }

    pub(super) fn summary(self, locale: EditorLocale) -> String {
        let document = &self.session.document;
        let d = self.draft;
        let name = |index: Option<usize>| index.and_then(|i| document.nodes.get(i))
            .map_or("—", |n| short_node_name(&n.name));
        let (index, count, changed) = self.row();
        let editing_body = self.session.rig_controls.editing_colliders;
        let index = match index {
            Some(i) => format!("{}/{}{}", i + 1, count, if changed { "*" } else { "" }),
            None => locale.editor_label(if editing_body { "新碰撞体" } else { "新约束" }).into(),
        };
        let mut summary = if editing_body {
            match collider(self.session) {
                Some(c) if c.end.is_some() => format!("{index}  {} {} → {}",
                    locale.editor_label("胶囊"), name(Some(c.start)), name(c.end)),
                Some(c) => format!("{index}  {} {}", locale.editor_label("球体"), name(Some(c.start))),
                None => index,
            }
        } else {
            let mut text = format!("{index}  {} ← {}", name(d.node), name(d.target));
            if let RigKind::TwoBoneIk { pole: Some(pole) } = d.kind {
                text.push_str(&format!(" · {} {}", locale.editor_label("极向"), name(Some(pole))));
            }
            text
        };
        if document.rig_is_baked(self.session.clip) {
            summary.push_str(&format!(" · {}", locale.editor_label("已烘焙")));
        }
        summary
    }

    pub(super) fn label(self, op: RigAction, locale: EditorLocale) -> String {
        use RigAction::*;
        use RigKind::*;
        let d = self.draft;
        let body = self.session.rig_controls.editing_colliders;
        locale.editor_label(match op {
            Colliders => {
                let page = locale.editor_label(if body { "返回约束" } else { "身体碰撞" });
                return if self.hidden_changes() { format!("{page} *") } else { page.into() };
            }
            SetNode if body => "设为球心或起点",
            SetTarget if body => "设为胶囊终点",
            ClearEnd => "改为球体",
            Add if body => "添加碰撞体",
            Remove if body => "删除碰撞体",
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
            state.status = Panel::open(state).unwrap().hint().into();
        }
        state.changed();
        return Ok(());
    }
    let Some(panel) = Panel::open(state).filter(|p| p.enabled(op)) else { return Ok(()); };
    let mut draft = panel.draft;
    let selected = panel.session.selected_node;
    match op {
        Colliders => {
            let controls = &mut state.current_mut().unwrap().rig_controls;
            controls.editing_colliders = !controls.editing_colliders;
            if !controls.editing_colliders { controls.draft = Some(draft); }
            state.status = Panel::open(state).unwrap().hint().into();
        }
        Previous | Next | Reset => {
            let index = panel.row().0.unwrap_or(0);
            let index = match op { Next => index + 1, Previous => index - 1, _ => index };
            let controls = &mut state.current_mut().unwrap().rig_controls;
            if controls.editing_colliders {
                controls.collider_index = index;
                controls.collider_draft = None;
            } else {
                controls.index = index;
                controls.draft = None;
                controls.new_constraint_edited = false;
            }
        }
        Controller => {
            let translation = runtime.and_then(|r| rig::controller_position(state, r)).ok_or("请等当前帧姿势显示后再创建控制器")?;
            let name = if name.trim().is_empty() { format!("Control_{}", panel.session.document.nodes.len()) }
                else { name.trim().to_owned() };
            state.current_mut().unwrap().rig_controls.draft = Some(draft);
            return rig::request(state, RigEdit::AddController { name, translation });
        }
        Add | Apply | Remove => {
            let (index, count, _) = panel.row();
            let editing_body = panel.session.rig_controls.editing_colliders;
            let edit = match (op, editing_body) {
                (Remove, true) => RigEdit::RemoveCollider { index: index.expect("已选碰撞体") },
                (Add, true) => RigEdit::AddCollider(collider(panel.session).expect("已设碰撞起点")),
                (Apply, true) => RigEdit::ReplaceCollider { index: index.expect("已选碰撞体"),
                    collider: collider(panel.session).expect("已设碰撞起点") },
                (Remove, false) => RigEdit::Remove { index: index.expect("已选约束") },
                (Add, false) => RigEdit::Add(constraint(draft).expect("已核对受控端和目标")),
                (Apply, false) => RigEdit::Replace { index: index.expect("已选约束"),
                    constraint: constraint(draft).expect("已核对受控端和目标") },
                _ => unreachable!(),
            };
            rig::request(state, edit)?;
            // 碰撞体在结构采用后选中新行。约束保持原索引策略，失败时仍以草稿索引为准。
            if op == Add && !editing_body { state.current_mut().unwrap().rig_controls.index = count; }
            return Ok(());
        }
        Bake => return rig::bake(state, super::types::BakeTarget::Rig),
        _ if panel.session.rig_controls.editing_colliders => {
            let body = match (op, collider(panel.session)) {
                // 首次拾取先给出可编辑的球体。更换起点保留已填半径和终点。
                (SetNode, old) => BodyCollider { start: selected.expect("已选碰撞起点"),
                    end: old.and_then(|c| c.end), radius: old.map_or(0.1, |c| c.radius) },
                (SetTarget, Some(c)) => BodyCollider { end: selected, ..c },
                (ClearEnd, Some(c)) => BodyCollider { end: None, ..c },
                _ => return Ok(()),
            };
            state.current_mut().unwrap().rig_controls.collider_draft = Some(body);
        }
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
            edit_constraint(state.current_mut().unwrap(), draft);
        }
    }
    state.changed();
    Ok(())
}
