//! 保存前分帧冻结摆放记录和精确预览所有权。

use std::ops::Bound::{Excluded, Unbounded};

use bevy::prelude::*;
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{SceneId, ScenePlacementRecord, ScenePlacementsAsset};

// 沿用摆放保存每帧的记录与实例合计额度，快照和退休共享同一预算。
pub(super) const RECORD_BUDGET: usize = 256;
use crate::authoring::{AuthoringRetirement, EditorAuthoringSession, resources::PlacementPreviewHandoffSnapshot};
use crate::components::EditorPlacedAsset;

pub(super) type PlacementPreviewRoots<'w, 's> = Query<'w, 's, (
    Option<&'static ScenePlacementInstance>,
    Option<&'static Transform>,
    Option<&'static ChildOf>,
), With<EditorPlacedAsset>>;

#[derive(Default)]
pub(in crate::authoring) struct PlacementSaveCapture {
    identity: Option<(SceneId, u64, u64, u64)>,
    records: Vec<ScenePlacementRecord>,
    previews: Vec<PlacementPreviewHandoffSnapshot>,
    preview_after: Option<String>,
}

impl PlacementSaveCapture {
    pub(super) fn poll(&mut self, session: &EditorAuthoringSession, requested: bool,
        retirement: Option<&mut AuthoringRetirement>) {
        if self.identity.as_ref().is_some_and(|(scene_id, revision, structure, pose)| {
            !requested || session.draft.as_ref().is_none_or(|draft| &draft.scene_id != scene_id)
                || (*revision, *structure, *pose) != (session.revision, session.placement_structure_revision,
                    session.placement_derived_pose_revision)
        }) {
            self.identity = None;
            self.preview_after = None;
        }
        if self.identity.is_none() && (!self.records.is_empty() || !self.previews.is_empty()) {
            if let Some(retirement) = retirement {
                retirement.push(std::mem::take(self)); // 取消或换代时将整份旧输入移交原后台回收槽。
            } else {
                // 独立保存夹具没有后台回收资源时也分帧释放。
                let records = self.records.len().min(RECORD_BUDGET);
                self.records.truncate(self.records.len() - records);
                self.previews.truncate(self.previews.len().saturating_sub(RECORD_BUDGET - records));
            }
        }
    }

    pub(super) fn step(&mut self, session: &EditorAuthoringSession, roots: &PlacementPreviewRoots<'_, '_>) -> bool {
        self.step_with(session, |scene, id, root| {
            let (instance, transform, parent) = roots.get(root).ok()?;
            PlacementPreviewHandoffSnapshot::from_components(scene, id, root, instance, transform, parent)
        })
    }

    /// 普通保存与 Blender 交接共用记录快照和帧预算，各自从原世界上下文读取预览根。
    pub(in crate::authoring) fn step_with(&mut self, session: &EditorAuthoringSession,
        mut preview: impl FnMut(&SceneId, &str, Entity) -> Option<PlacementPreviewHandoffSnapshot>) -> bool {
        let Some(draft) = session.draft.as_ref() else { return true; };
        let Some(copied) = self.step_records(session) else { return false; };
        if self.preview_after.is_none() { self.previews.reserve_exact(session.placement_previews.len()); }

        // 预览按稳定ID从上次位置继续，每项保留实体版本、姿态、父子关系的原有交接证据。
        let bound = self.preview_after.as_deref().map_or(Unbounded, Excluded);
        let mut previews = session.placement_previews.range::<str, _>((bound, Unbounded));
        let mut last = None;
        for (id, &root) in previews.by_ref().take(RECORD_BUDGET - copied) {
            last = Some(id);
            if let Some(snapshot) = preview(&draft.scene_id, id, root) {
                self.previews.push(snapshot);
            }
        }
        if let Some(last) = last {
            self.preview_after = Some(last.clone());
        }
        previews.next().is_none()
    }

    /// 清单只核对摆放数据，不采集、不分配实体交接信息。剩余帧预算仍由正式保存交给预览。
    pub(in crate::authoring::save) fn step_records(&mut self, session: &EditorAuthoringSession) -> Option<usize> {
        let draft = session.draft.as_ref()?;
        let source = &draft.placements.placements;
        if self.identity.is_none() {
            if !self.records.is_empty() || !self.previews.is_empty() { return None; }
            self.identity = Some((draft.scene_id.clone(), session.revision, session.placement_structure_revision,
                session.placement_derived_pose_revision));
            self.records.reserve_exact(source.len());
        }
        let start = self.records.len();
        let copied = (source.len() - start).min(RECORD_BUDGET);
        self.records.extend(source[start..start + copied].iter().cloned());
        (self.records.len() == source.len()).then_some(copied)
    }

    pub(in crate::authoring) fn take(&mut self, source: &ScenePlacementsAsset)
        -> (ScenePlacementsAsset, Vec<PlacementPreviewHandoffSnapshot>) {
        let capture = std::mem::take(self);
        (ScenePlacementsAsset {
            schema_version: source.schema_version,
            scene_id: source.scene_id.clone(),
            placements: capture.records,
        }, capture.previews)
    }
}
