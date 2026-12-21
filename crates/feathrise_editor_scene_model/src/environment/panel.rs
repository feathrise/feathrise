//! 场景只发布当前环境配置和保存状态，不把作者会话、文件窗或撤销栈暴露给预览插件。

use bevy::{prelude::*, text::FontSourceTemplate};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_ui::metrics;
use feathrise_scene_content::{ActiveDynamicScene, ResolvedSceneEnvironment, SceneEnvironmentDescriptor, SceneEnvironmentSource, SceneId, SceneSkyMode};

use super::GlobalEnvironmentAuthoringState;

/// 已匹配场景身份的最小回显数据。固定场景没有可编辑的环境参数。
#[derive(Clone, PartialEq)]
pub struct EnvironmentDraft {
    pub scene_id: SceneId,
    pub display_name: String,
    pub runtime_scene: String,
    pub environment: Option<SceneEnvironmentDescriptor>,
    pub dirty: bool,
}

#[derive(Resource, Default)]
pub struct SharedEnvironment {
    pub open: bool,
    pub selected_scene_id: Option<SceneId>,
    pub loading: bool,
    pub saving: bool,
    pub global_saving: bool,
    pub revision: u64,
    pub draft: Option<EnvironmentDraft>,
    pub resolved: Option<ResolvedSceneEnvironment>,
}

impl SharedEnvironment {
    pub fn value(&self) -> Option<&ResolvedSceneEnvironment> { self.resolved.as_ref() }

    pub fn dynamic(&self) -> Option<(&SceneId, &SceneEnvironmentDescriptor)> {
        let draft = self.draft.as_ref()?;
        Some((&draft.scene_id, draft.environment.as_ref()?))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum EnvironmentPage {
    #[default]
    Scene,
    Library,
}

#[derive(Resource)]
pub struct EnvironmentPageState {
    pub page: EnvironmentPage,
    /// 引用列表属于打开它的场景，切换草稿后旧卡片的点击必须失效。
    pub choosing_shared: Option<SceneId>,
    pub naming: Option<NameAction>,
    folds: [[bool; 5]; 2],
}

impl Default for EnvironmentPageState {
    fn default() -> Self {
        Self { page: EnvironmentPage::Scene, choosing_shared: None, naming: None,
            folds: [[true, false, false, false, false]; 2] }
    }
}

impl EnvironmentPageState {
    pub fn expanded(&self, group: Group) -> bool { self.folds[page_index(self.page)][group as usize] }
    pub fn toggle(&mut self, group: Group) {
        let open = &mut self.folds[page_index(self.page)][group as usize];
        *open = !*open;
    }
}

/// 三个来源按钮表示实际采用的环境。旧场景的逐项配置和缺失方案时的回退都来自场景自身。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceChoice { ProjectDefault, Shared, Scene }

impl SourceChoice {
    pub fn current(source: Option<&SceneEnvironmentSource>, shared: &SharedEnvironment) -> Option<Self> {
        Some(match source? {
            SceneEnvironmentSource::Legacy | SceneEnvironmentSource::Local => Self::Scene,
            _ if shared.value().is_some_and(|env| env.missing_profile.is_some()) => Self::Scene,
            SceneEnvironmentSource::InheritDefault => Self::ProjectDefault,
            SceneEnvironmentSource::Shared(_) => Self::Shared,
        })
    }

    pub fn label(self) -> &'static str {
        match self { Self::ProjectDefault => "工程默认", Self::Shared => "引用方案", Self::Scene => "场景自身" }
    }
}

pub enum NameAction { New, Copy(String), Rename(String) }

#[derive(Component, Clone)]
pub enum LibraryButton {
    Page(EnvironmentPage),
    Source(SourceChoice), OpenLinked, Fold(Group), ConfirmName, CancelName,
    MakeLocal,
    UseShared(String),
    Select(String),
    Create,
    Duplicate,
    Rename,
    SetDefault,
    GlobalSkyMode(SceneSkyMode),
    ChooseSkybox,
    ClearSkybox,
}

#[derive(Component, Clone, Copy)]
pub struct ProfileList(pub EnvironmentPage);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Sky, Light, Time, Wind, Details }

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Sky => "天空与环境光", Self::Light => "太阳与月光",
            Self::Time => "时间与天气", Self::Wind => "背景风", Self::Details => "来源与实时读数",
        }
    }
}

#[derive(Component, Clone, Copy)]
pub enum Caption {
    ActiveSource, Heading, TimeWeather, Scope, SkyMode, Asset, StartTime, Date, Pause, Weather, Transition, WindMode, WindGrade, Impact, Count, Summary(Group),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnvironmentTextField {
    #[default]
    SceneContext,
    SceneSource,
    SceneHint,
    CurrentValues,
    SceneFeedback,
    GlobalFeedback,
}

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EnvironmentSidebarText(pub EnvironmentTextField);

#[derive(Component, Clone, Copy, Default)]
pub struct EnvironmentMapControls;

#[derive(Clone, Debug, PartialEq)]
pub enum SkySource { Scene, Profile(String) }

/// 异步加载期间保留本卡请求。切换来源或滚出可见范围立即放开。
#[derive(Component, Default)]
pub struct CubeRequest(pub Option<Handle<Image>>);

#[derive(Component, Clone)]
#[require(CubeRequest)]
pub struct SkyPreview {
    pub source: SkySource,
    pub page: EnvironmentPage,
}

pub fn font(size: f32) -> impl Scene {
    bsn! { TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
        font_size: px(size) } }
}

pub fn sky_view(source: SkySource, page: EnvironmentPage, node: Node) -> impl Scene {
    let preview = SkyPreview { source, page };
    bsn! { ~{preview} ~{node} Pickable::IGNORE
        Children [ Text("") @font(metrics::FONT_HINT) TextColor(Color::WHITE)
            Node { position_type: PositionType::Absolute, right: px(4), bottom: px(2), max_width: percent(100) }
            TextShadow::default() Pickable::IGNORE ] }
}

pub fn linked_id<'a>(source: Option<&'a SceneEnvironmentSource>, global: &'a GlobalEnvironmentAuthoringState) -> Option<&'a str> {
    match source {
        Some(SceneEnvironmentSource::InheritDefault) => Some(&global.draft.library.default_profile_id),
        Some(SceneEnvironmentSource::Shared(id)) => Some(id),
        _ => None,
    }
}

pub fn page_index(page: EnvironmentPage) -> usize { usize::from(page == EnvironmentPage::Library) }

impl EnvironmentPage {
    /// 天气输出只有一份，只能作为当前运行场景或其实际引用方案的实时风级。
    pub fn live_wind_grade(self, draft: Option<(&SceneId, &SceneEnvironmentSource)>,
        global: &GlobalEnvironmentAuthoringState, active: Option<&ActiveDynamicScene>,
        weather: Option<&feathrise_atmosphere::WeatherOutput>) -> Option<f32> {
        let (scene, source) = draft?;
        if active?.scene_id.as_ref() != Some(scene) { return None; }
        if self == Self::Library {
            let linked = linked_id(Some(source), global)?;
            if global.selected_environment_id.as_deref() != Some(linked) { return None; }
        }
        Some(weather?.wind_grade).filter(|grade| grade.is_finite())
    }
}
