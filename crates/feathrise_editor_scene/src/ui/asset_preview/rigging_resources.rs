//! 一次只保留一个模型的关节草稿和一个真正运行中的后台槽。

use std::sync::atomic::Ordering;

use bevy::prelude::*;

use feathrise_editor_glb_model::rigging::{AnimationAsset, Landmarks, RigBackend, RigSource};

use super::{
    context::Candidate,
    types::*,
};

pub(super) struct MarkerDraft {
    pub input: std::sync::Arc<dyn RigSource>,
    pub suggested: Landmarks,
    pub points: Landmarks,
    pub frame: Option<RigFrame>,
    pub selected: Option<usize>,
}

pub(super) struct Session {
    pub source: SourceKey,
    pub draft: Option<MarkerDraft>,
    pub result: Option<String>,
    pub animations: Vec<AnimationAsset>,
    pub reference_path: Option<String>, // 左侧真实文件行的选择，允许检测完成前先记住一次点击。
    pub selected_file: Option<usize>,
    pub notice: Notice,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl Session {
    pub(super) fn new(source: SourceKey) -> Self {
        Self {
            source,
            draft: None,
            result: None,
            animations: Vec::new(),
            reference_path: None,
            selected_file: None,
            notice: Notice::Inspecting,
            warnings: Vec::new(),
            error: None,
        }
    }

    pub(super) fn matches(&self, source: Candidate<'_>) -> bool {
        if let Some(output) = &self.result {
            // 发布回执跟随独立的已绑骨模型，原件可以重新发起绑骨。
            return source.root == self.source.root && source.path == output && source.entry == Entry::Skinned;
        }
        source.entry == Entry::Unskinned && source.same_generation(&self.source)
    }

    pub(super) fn reference_mode(&self) -> bool {
        self.result.is_none()
    }

    pub(super) fn file(&self) -> Option<&AnimationAsset> {
        self.animations.get(self.selected_file?)
    }

    pub(super) fn reference_ready(&self, backend: RigBackend) -> bool {
        // 显式选择不兼容文件时必须让作者决定是否切回内置，不能悄悄换一套骨架。
        match self.reference_path {
            Some(_) => self.file().is_some(),
            None => backend == RigBackend::Native,
        }
    }

    pub(super) fn use_humanoid(&mut self) {
        self.reference_path = None;
        self.selected_file = None;
    }

    pub(super) fn choose_reference(&mut self, path: &str) {
        if self.reference_path.as_deref() != Some(path) {
            self.reference_path = Some(path.to_owned());
        }
        self.resolve_reference();
    }

    pub(super) fn resolve_reference(&mut self) {
        // 后台索引按工程路径排序，区分同名文件，主线程只查一次显式选择。
        self.selected_file = self.reference_path.as_deref().and_then(|path| {
            let index = self.animations.binary_search_by(|file| file.path.as_str().cmp(path)).ok()?;
            self.animations[index].can_reference.then_some(index)
        });
    }
}

#[derive(Resource, Default)]
pub(crate) struct RiggingState {
    pub(super) manual: Option<super::manual::Tool>,
    pub(super) backend: RigBackend,
    pub(super) session: Option<Session>,
    pub(super) work: Option<Work>,
    pub(super) drag: Option<LandmarkDrag>,
    pub(super) panel_open: bool,
    pub(super) mouse_owned: bool,
    pub(super) independent_markers: bool, // 默认同步两侧，作者可切换成单点编辑。
}

impl RiggingState {
    pub(in crate::ui::asset_preview) fn manual_active(&self, preview: &super::super::AssetPreviewState) -> bool {
        self.manual.as_ref().is_some_and(|tool| tool.matches(preview))
    }

    pub(crate) fn mounted_tool(&self, preview: &super::super::AssetPreviewState) -> bool {
        preview.scene_tool_active() && (self.current_source(preview).is_some() || self.manual_active(preview))
    }

    fn current_source(&self, preview: &super::super::AssetPreviewState) -> Option<&Session> {
        self.session.as_ref().filter(|session| {
            self.panel_open && preview.selected_path.as_deref() == Some(session.source.path.as_str())
                && preview.model.as_ref().is_some_and(|model| model.generation == session.source.generation)
        })
    }

    fn active_draft(
        &self,
        root: &std::path::Path,
        preview: &super::super::types::AssetPreviewState,
    ) -> Option<&MarkerDraft> {
        self.current_source(preview).filter(|session| session.source.root == root)?.draft.as_ref()
    }

    pub(crate) fn front_yaw(
        &self,
        root: &std::path::Path,
        preview: &super::super::types::AssetPreviewState,
    ) -> f32 {
        self.active_draft(root, preview)
            .and_then(|draft| draft.frame)
            .map_or(0.0, RigFrame::yaw)
    }

    pub(crate) fn selected_landmark(
        &self,
        root: &std::path::Path,
        preview: &super::super::types::AssetPreviewState,
    ) -> Option<Vec3> {
        let draft = self.active_draft(root, preview)?;
        let (key, _) = LANDMARKS.get(draft.selected?)?;
        let point = Vec3::from_array(*draft.points.get(*key)?);
        point.is_finite().then_some(point)
    }

    pub(crate) fn owns_mouse(&self) -> bool {
        self.mouse_owned || self.drag.is_some()
    }

    pub(crate) fn exit_pending(&self) -> bool {
        self.work.is_some()
    }

    pub(super) fn cancel_work(&self) {
        if let Some(work) = &self.work {
            work.cancelled.store(true, Ordering::Release);
        }
    }
}

impl Drop for RiggingState {
    fn drop(&mut self) {
        self.cancel_work();
    }
}

#[cfg(feature = "validation")]
impl RiggingState {
    /// 验收只读真实采用状态，不开放任何跳过按钮、绑骨后端或发布事务的写入口。
    pub(crate) fn validation_status(&self) -> RigValidationStatus<'_> {
        let session = self.session.as_ref();
        RigValidationStatus {
            native: self.backend == RigBackend::Native,
            open: self.panel_open,
            busy: self.work.is_some(),
            source: session.map(|session| session.source.path.as_str()),
            notice: session.map(|session| format!("{:?}", session.notice)),
            output: session.and_then(|session| session.result.as_deref()),
            landmarks: session
                .and_then(|session| session.draft.as_ref())
                .map_or(0, |draft| draft.points.len()),
            reference: session.and_then(|session| session.reference_path.as_deref()),
            animation: session
                .and_then(Session::file)
                .map(|asset| asset.path.as_str()),
            error: session.and_then(|session| session.error.as_deref()),
        }
    }

    pub(crate) fn validation_landmark(&self, index: usize) -> Option<[f32; 3]> {
        let (key, _) = LANDMARKS.get(index)?;
        self.session
            .as_ref()?
            .draft
            .as_ref()?
            .points
            .get(*key)
            .copied()
    }

    pub(crate) fn validation_mirror_enabled(&self) -> bool {
        !self.independent_markers
    }

    pub(in crate::ui::asset_preview) fn validation_reset(&self) -> bool {
        self.session.as_ref().and_then(|session| session.draft.as_ref())
            .is_some_and(|draft| draft.selected.is_none() && draft.points == draft.suggested)
    }
}

#[cfg(feature = "validation")]
pub(crate) struct RigValidationStatus<'a> {
    pub native: bool,
    pub open: bool,
    pub busy: bool,
    pub source: Option<&'a str>,
    pub notice: Option<String>,
    pub output: Option<&'a str>,
    pub landmarks: usize,
    pub reference: Option<&'a str>,
    pub animation: Option<&'a str>,
    pub error: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn candidate(root: &str, generation: u64) -> Candidate<'_> {
        Candidate {
            root: Path::new(root),
            path: "models/humanoid.glb",
            generation,
            entry: Entry::Unskinned,
        }
    }

    #[test]
    fn published_rig_receipt_only_matches_the_skinned_output() {
        let first = candidate("project-a/assets", 1);
        let mut session = Session::new(first.key());
        assert!(session.matches(first));
        assert!(!session.matches(candidate("project-a/assets", 2)));
        let output = Candidate {
            path: "models/humanoid_rigged.glb", generation: 2, entry: Entry::Skinned, ..first
        };
        session.result = Some(output.path.into());
        assert!(!session.matches(first));
        assert!(!session.matches(Candidate { entry: Entry::Unskinned, ..output }));
        assert!(!session.matches(Candidate { root: Path::new("project-b/assets"), ..output }));
        assert!(session.matches(output));
        assert!(session.matches(Candidate { generation: 3, ..output }));
    }

    #[test]
    fn explicit_reference_resolves_by_full_path() {
        let source = candidate("assets", 1);
        let mut session = Session::new(source.key());
        assert!(session.reference_ready(RigBackend::Native));
        assert!(!session.reference_ready(RigBackend::Blender));
        session.choose_reference("b/idle.glb"); // 检测期间已点击文件，目录还在后台。
        assert!(session.file().is_none());
        assert!(!session.reference_ready(RigBackend::Native));
        session.animations = vec![
            AnimationAsset {
                path: "a/idle.glb".into(),
                clips: vec!["Other".into()],
                can_reference: false,
            },
            AnimationAsset {
                path: "b/idle.glb".into(),
                clips: vec!["Idle".into(), "Walk".into()],
                can_reference: true,
            },
        ];
        session.resolve_reference();
        assert_eq!(session.selected_file, Some(1));
        assert!(session.reference_ready(RigBackend::Blender));
        session.choose_reference("a/idle.glb");
        assert!(session.file().is_none());
        assert!(!session.reference_ready(RigBackend::Native));
        session.use_humanoid();
        assert!(session.reference_ready(RigBackend::Native));
        assert!(session.reference_path.is_none());
    }
}
