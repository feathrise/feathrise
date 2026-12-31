//! 同类网格摆放的共同 LOD 属性。只冻结当前选集的权限和策略，网格、组件和源文件都留在各自的原记录中。

mod mixed;
pub(crate) use mixed::{MixedNumber, install};

use std::{collections::HashSet, mem::{Discriminant, discriminant}, sync::Arc};

use bevy::prelude::*;
use feathrise_scene_content::{MeshLodPolicy, SceneId, ScenePlacementAssetTarget, ScenePlacementRecord};

use super::{PlacementPropertiesSection as Section, PlacementTransformAction as Action, PlacementTransformField as Field, lod};
use crate::{
    authoring::{
        AuthoringRetirement, CourtyardBatchChange, EditorAuthoringSession, EditorCommand,
        courtyards::{CourtyardAuthoringState, queue_visual_sync},
        placement_deletion::PlacementDeletionIdentity,
    },
    resources::SceneEditorState,
    ui::scene_objects::{SceneObjectState, effective_metadata},
    viewport::multi_select::{PlacementSelectionSet, SelectedMember},
};

const FIELDS: [Field; 4] = [Field::LodScreenError, Field::LodHysteresis, Field::LodSafeNear, Field::LodCollisionError];
const STALE: &str = "多选对象或编辑权限已变化，请重新选择";
pub(super) const MIXED_KIND: &str = "请只选择同类网格摆放";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value<T> {
    Unavailable,
    Mixed,
    Common(T),
}

impl<T: PartialEq> Value<T> {
    /// 只聚合可写成员。任一成员没有这个数值时隐藏该字段，不拿 0 代替继承值。
    fn include(&mut self, value: Option<T>, first: bool) {
        match value {
            None => *self = Self::Unavailable,
            Some(value) if first => *self = Self::Common(value),
            Some(value) if matches!(self, Self::Common(old) if *old != value) => *self = Self::Mixed,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Edit {
    Mode(Action),
    Number(Field, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Access {
    Locked,
    ReadOnly,
    Writable(Discriminant<ScenePlacementAssetTarget>, Option<MeshLodPolicy>),
}

impl Access {
    fn of(record: &ScenePlacementRecord, session: &EditorAuthoringSession, objects: Option<&SceneObjectState>) -> Self {
        let metadata = effective_metadata(objects, session, record);
        if metadata.locked {
            Self::Locked
        } else if !metadata.selectable() || record.building_preset_id.is_some() || !Section::DisplayLod.supported_by(record) {
            Self::ReadOnly
        } else {
            Self::Writable(discriminant(&record.asset_target), record.mesh_lod)
        }
    }
}

/// 展示、按下和提交共享同一份绑定。相同场景 ID 重开、同数量换选或锁定成员对调都不能借用旧输入。
#[derive(Clone, Debug)]
pub(crate) struct Batch {
    scene: SceneId,
    document: PlacementDeletionIdentity,
    revision: u64,
    saved: u64,
    selection_revision: u64,
    members: Arc<Vec<SelectedMember>>,
    access: Arc<[Access]>,
    pub(crate) writable: usize,
    pub(crate) locked: usize,
    pub(crate) unwritable: usize,
    pub(crate) display: Value<Action>,
    pub(crate) collision: Value<Action>,
    numbers: [Value<f32>; FIELDS.len()],
    seeds: [Option<f32>; FIELDS.len()],
}

impl Batch {
    fn ready(session: &EditorAuthoringSession, selection: &PlacementSelectionSet, objects: Option<&SceneObjectState>) -> bool {
        // 树多选允许锁定对象留在选集中，不能套用要求全部成员可拾取的视口变换门。
        selection.members.len() > 1 && selection.ready_for(session)
            && !selection.box_busy() && !selection.owns_mouse() && !session.saving
            && !session.source_glb_busy && !session.vegetation_cross_busy
            && !objects.is_some_and(SceneObjectState::busy)
    }

    pub(crate) fn capture(
        session: &EditorAuthoringSession, selection: &PlacementSelectionSet, objects: Option<&SceneObjectState>,
    ) -> Result<Self, &'static str> {
        if !Self::ready(session, selection, objects) { return Err("多选属性暂不可用"); }
        let draft = session.draft.as_ref().ok_or(STALE)?;
        let mut batch = Self {
            scene: draft.scene_id.clone(),
            document: session.placement_deletions.identity(),
            revision: session.revision,
            saved: session.successful_save_sequence,
            selection_revision: selection.revision,
            members: selection.members.clone(),
            access: Arc::default(),
            writable: 0, locked: 0, unwritable: 0,
            display: Value::Unavailable, collision: Value::Unavailable,
            numbers: [Value::Unavailable; FIELDS.len()],
            seeds: [None; FIELDS.len()],
        };
        let mut seen = HashSet::with_capacity(selection.members.len());
        let mut access = Vec::with_capacity(selection.members.len());
        let mut kind = None;
        for member in selection.members.iter() {
            let record = draft.placements.placements.get(member.index)
                .filter(|record| record.id == member.id && seen.insert(&member.id)).ok_or(STALE)?;
            let permission = Access::of(record, session, objects);
            access.push(permission);
            match permission {
                Access::Locked => batch.locked += 1,
                Access::ReadOnly => batch.unwritable += 1,
                Access::Writable(class, _) => {
                    // 以摆放种类区分操作能力，模型路径、组件、材质、控制器和碰撞值都允许各不相同。
                    if kind.replace(class).is_some_and(|previous| previous != class) {
                        return Err(MIXED_KIND);
                    }
                    let first = batch.writable == 0;
                    let (display, collision) = lod::modes(record);
                    batch.display.include(Some(display), first);
                    batch.collision.include(Some(collision), first);
                    for (i, field) in FIELDS.into_iter().enumerate() {
                        let value = field.supported_by(record).then(|| field.value(record));
                        if first { batch.seeds[i] = value; }
                        batch.numbers[i].include(value, first);
                    }
                    batch.writable += 1;
                }
            }
        }
        batch.access = access.into();
        Ok(batch)
    }

    pub(crate) fn current(&self, session: &EditorAuthoringSession, selection: &PlacementSelectionSet, objects: Option<&SceneObjectState>) -> bool {
        Self::ready(session, selection, objects)
            && self.document.matches(&session.placement_deletions)
            && selection.scene_id.as_ref() == Some(&self.scene)
            && self.saved == session.successful_save_sequence
            && self.revision == session.revision && self.selection_revision == selection.revision
            && Arc::ptr_eq(&self.members, &selection.members)
    }

    pub(crate) fn field(&self, field: Field) -> Value<f32> {
        FIELDS.iter().position(|candidate| *candidate == field).map_or(Value::Unavailable, |index| self.numbers[index])
    }

    /// 混合值只用第一项可写记录的真值作相对拖动起点。并非人人可写的字段没有起点。
    pub(crate) fn seed(&self, field: Field) -> Option<f32> {
        let i = FIELDS.iter().position(|candidate| *candidate == field)?;
        match self.numbers[i] {
            Value::Unavailable => None,
            Value::Common(_) | Value::Mixed => self.seeds[i],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply(
        &self, edit: Edit, commands: &mut Commands, session: &mut EditorAuthoringSession,
        selection: &PlacementSelectionSet, objects: Option<&SceneObjectState>,
        courtyard: &mut CourtyardAuthoringState, editor: &mut SceneEditorState,
    ) -> Result<usize, String> {
        if !self.current(session, selection, objects) || !editor.open || editor.selected_scene_id.as_ref() != Some(&self.scene)
            || editor.close_requested || editor.scene_transition_in_progress || editor.pending_scene_transition.is_some()
            || editor.new_scene_dialog_open || editor.unsaved_changes_confirmation_open()
            || editor.save_requested || editor.undo_requested || editor.redo_requested
            || courtyard.save_pending() || courtyard.visual_sync_pending()
        {
            return Err(STALE.into());
        }
        if self.writable == 0 { return Err("所选摆放没有可写的共同属性".into()); }
        if let Edit::Number(field, _) = edit && self.field(field) == Value::Unavailable {
            return Err("所选摆放没有这个共同字段".into());
        }
        let draft = session.draft.as_ref().ok_or(STALE)?;
        let mut changed = Vec::new();
        for (member, access) in self.members.iter().zip(self.access.iter()) {
            let before = draft.placements.placements.get(member.index)
                .filter(|record| record.id == member.id && Access::of(record, session, objects) == *access)
                .ok_or(STALE)?;
            if !matches!(access, Access::Writable(..)) { continue; }
            let mut after = before.clone();
            match edit {
                Edit::Mode(action) => if !lod::set_mode(action, &mut after)? { continue; },
                Edit::Number(field, value) => {
                    if field.value(before) == value { continue; }
                    if !field.set_value(&mut after, value) { return Err("网格 LOD 数值无效".into()); }
                }
            }
            changed.push((member.index, before.clone(), after));
        }
        if changed.is_empty() { return Ok(0); }
        // 前后记录逐项取自自身。首写和回放共用完整预检，任何失败都不改变其他对象、历史或预览根。
        let history = CourtyardBatchChange::for_placements(Vec::new(), changed)?;
        let updates = history.apply_records(session.draft.as_mut().ok_or(STALE)?, false)?;
        let count = updates.len();
        let retired = session.push_history_branch(EditorCommand::CourtyardBatch(Arc::new(history)));
        if !retired.is_empty() {
            commands.queue(move |world: &mut World| world.get_resource_or_init::<AuthoringRetirement>().push(retired));
        }
        session.mark_changed(editor);
        queue_visual_sync(commands, courtyard, session, updates);
        Ok(count)
    }
}

#[cfg(test)]
mod tests;
