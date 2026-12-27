//! 动画检查的只读报告。片段和通道下标只对捕获的会话、文档与模型代次有效。
use super::{AnimationDocumentVersion, AnimationEditorState, PlaybackMode};

#[derive(Debug)]
pub struct QualityReport {
    pub version: AnimationDocumentVersion,
    pub source_revision: u64,
    pub generation: Option<u64>,
    pub clips: usize,
    pub fps: u32,
    pub loops: bool,
    pub items: Vec<QualityFinding>,
    /// 无可靠支撑段的片段仍检查其他项目，不能把“未测量”算成滑步或通过。
    pub gait_skipped: Vec<(usize, String)>,
    pub index: usize,
}

impl QualityReport {
    pub fn new(state: &AnimationEditorState) -> Option<Self> {
        let session = state.current()?;
        Some(Self {
            version: AnimationDocumentVersion::capture(session),
            source_revision: state.source_revision,
            generation: state.model_generation.as_ref().map(|(_, generation)| *generation),
            clips: session.document.clips.len(),
            fps: state.fps,
            loops: state.playback == PlaybackMode::Loop,
            items: Vec::new(),
            gait_skipped: Vec::new(),
            index: 0,
        })
    }

    /// 更换片段、播放位置或显示帧率不改变原曲线。换源、重开、保存或改键后不可复用旧下标。
    pub fn matches(&self, state: &AnimationEditorState) -> bool {
        state.source_revision == self.source_revision
            && state.model_generation.as_ref().map(|(_, generation)| *generation) == self.generation
            && state.current().is_some_and(|s| !s.source_changed && self.version.matches(s))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityFinding {
    pub clip: usize,
    pub node: usize,
    /// 脚踝可只受祖先驱动。没有自身轨道时仍能按骨骼定位。
    pub channel: Option<usize>,
    /// 时间始终使用 GLB 秒值，保留帧间键；只在展示时换算帧号。
    pub time: f32,
    pub kind: QualityKind,
    pub repair_key: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QualityKind {
    Rotation { degrees: f32 },
    Scale { axis: usize, value: f32 },
    Slip { meters: f32 },
    TranslationSeam { meters: f32 },
    RotationSeam { degrees: f32 },
    ScaleSeam { ratio: f32 },
}

impl QualityFinding {
    pub fn description(self) -> (&'static str, String) {
        use QualityKind::*;
        match self.kind {
            Rotation { degrees } => ("疑似旋转翻转", format!("{degrees:.1}°")),
            Scale { axis, value } => ("异常缩放", format!("{} {value}", ["X", "Y", "Z"][axis])),
            Slip { meters } => ("支撑期滑步", format!("{:.1} cm", meters * 100.)),
            TranslationSeam { meters } => ("循环位置接缝", format!("{:.1} cm", meters * 100.)),
            RotationSeam { degrees } => ("循环旋转接缝", format!("{degrees:.2}°")),
            ScaleSeam { ratio } => ("循环缩放接缝", format!("{:.2}%", ratio * 100.)),
        }
    }
}
