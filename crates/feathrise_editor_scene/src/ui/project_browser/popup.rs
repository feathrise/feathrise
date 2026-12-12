//! 文件类型、点击方式和动画展开共用一个锚定浮层；动作只接受当前目录与原片段身份。

mod scene;

use super::{filter::ProjectTypeFilterButton, input::BrowserInputGate, ProjectBrowserState, ProjectBrowserView};
use crate::{
    asset_catalog::{AssetTypeFilter, EditorAssetCatalog, project_files::EditorProjectFileCatalog},
    components::{AssetRowBinding, SceneEditorLeftPanelScroll},
    resources::SceneEditorState,
    ui::{asset_preview::PickProjectAnimationClip, rows::AssetViewport, systems::EDITOR_SCROLL_LINE_HEIGHT},
};
use bevy::{input::mouse::MouseWheel, prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::{EditorSettings, FileActivationSettings, ProjectInputSettings, editor_scroll_delta};
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use std::path::PathBuf;

pub(super) use scene::{bind_expanders, mount, show};
pub(super) use scene::activation_button;
pub(crate) use scene::spawn_expander;

#[derive(Component)]
pub(crate) struct ProjectTypeFilterOption(pub(crate) AssetTypeFilter);

#[derive(Component, Clone, Default)]
pub(super) struct FileActivationTrigger;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileActivationOption { directory: bool, single: bool }

impl FileActivationOption {
    // 文件和目录是两组独立偏好，改变其中一组不重置另一组。
    const ALL: [Self; 4] = [
        Self { directory: false, single: false }, Self { directory: false, single: true },
        Self { directory: true, single: false }, Self { directory: true, single: true },
    ];

    fn label(self, locale: EditorLocale) -> &'static str {
        locale.text(match (self.directory, self.single) {
            (false, false) => "file.activation.open_double",
            (false, true) => "file.activation.open_single",
            (true, false) => "file.activation.enter_double",
            (true, true) => "file.activation.enter_single",
        })
    }

    fn selected(self, settings: FileActivationSettings) -> bool {
        self.single == if self.directory { settings.single_click_directories } else { settings.single_click_files }
    }

    fn apply(self, settings: &mut FileActivationSettings) {
        if self.directory { settings.single_click_directories = self.single; }
        else { settings.single_click_files = self.single; }
    }
}

#[derive(Component, Default)]
pub(crate) struct ProjectAnimationExpand(pub(crate) Option<AssetRowBinding>);

#[derive(Component)]
pub(crate) struct ProjectAnimationClip {
    slot: usize,
    pub(crate) clip_index: Option<usize>,
}

#[derive(Component)]
pub(super) struct Choices;

struct FilterScope {
    view: ProjectBrowserView,
    root: PathBuf,
    context: Option<u64>,
}

struct ClipSource {
    revision: u64,
    viewport_revision: u64,
    entry_index: usize,
    path: String,
}

impl ClipSource {
    fn current(&self, browser: &ProjectBrowserState, catalog: &EditorAssetCatalog) -> bool {
        browser.assets_visible() && browser.type_filter == AssetTypeFilter::Animation
            && !catalog.is_loading() && catalog.adopted_type_filter == AssetTypeFilter::Animation
            && self.revision == catalog.applied_revision && self.viewport_revision == catalog.viewport_revision
            && catalog.entries.get(self.entry_index).is_some_and(|entry| entry.asset_path == self.path)
    }
}

enum PopupKind {
    Filter(FilterScope),
    Activation,
    Clips(ClipSource),
}

struct OpenPopup {
    anchor: Entity,
    kind: PopupKind,
    first: Option<usize>,
}

impl OpenPopup {
    fn new(anchor: Entity, kind: PopupKind) -> Self {
        Self { anchor, kind, first: None }
    }
}

#[derive(Resource, Default)]
pub(crate) struct ProjectBrowserPopup {
    open: Option<OpenPopup>,
    picked: Option<(ClipSource, usize)>,
    captured: bool,
}

impl ProjectBrowserPopup {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.open.is_some() || self.captured
    }
}

pub(super) fn control(
    gate: BrowserInputGate,
    editor: Res<SceneEditorState>,
    mut browser: ResMut<ProjectBrowserState>,
    mut files: ResMut<EditorProjectFileCatalog>,
    mut catalog: ResMut<EditorAssetCatalog>,
    mut popup: ResMut<ProjectBrowserPopup>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheels: MessageReader<MouseWheel>,
    viewport: AssetViewport,
    (settings, mut project_input): (Option<Res<EditorSettings>>, Option<ResMut<ProjectInputSettings>>),
    triggers: Query<(Entity, &EditorButtonClick, Has<FileActivationTrigger>),
        (Or<(With<ProjectTypeFilterButton>, With<FileActivationTrigger>)>, Changed<EditorButtonClick>)>,
    expanders: Query<(Entity, &ProjectAnimationExpand, &EditorButtonClick), Changed<EditorButtonClick>>,
    choices: Query<(&Node, Ref<EditorButtonClick>,
        Option<&ProjectTypeFilterOption>, Option<&ProjectAnimationClip>, Option<&FileActivationOption>),
        Or<(With<ProjectTypeFilterOption>, With<ProjectAnimationClip>, With<FileActivationOption>)>>,
    panel: Query<&RelativeCursorPosition, With<Choices>>,
    mut scrolls: Query<&mut ScrollPosition, (With<scene::ChoiceViewport>, Without<SceneEditorLeftPanelScroll>)>,
) {
    let delta = wheels.read()
        .map(|event| editor_scroll_delta(settings.as_deref(), event.unit, event.y, EDITOR_SCROLL_LINE_HEIGHT))
        .sum::<f32>();
    let was_open = popup.open.is_some();
    if popup.captured != was_open { popup.captured = was_open; }
    if !gate.context_available(&editor) || keys.just_pressed(KeyCode::F12) {
        if was_open { popup.open = None; }
        if keys.just_pressed(KeyCode::F12) { popup.captured = false; }
        return;
    }
    if let Some(open) = popup.open.as_ref() {
        let length = match &open.kind {
            PopupKind::Filter(scope) if browser.view == scope.view
                && files.source_context() == scope.context && files.project_root() == Some(scope.root.as_path()) => super::filter::FILTERS.len(),
            PopupKind::Activation if project_input.is_some() => FileActivationOption::ALL.len(),
            PopupKind::Clips(source) if source.current(&browser, &catalog) && viewport.is_current(&catalog) =>
                catalog.animation_clips(&source.path).len(),
            _ => 0,
        };
        if length == 0 || keys.just_pressed(KeyCode::Escape)
            || mouse.just_pressed(MouseButton::Right) || mouse.just_pressed(MouseButton::Middle)
        {
            popup.open = None;
            return;
        }
        let Ok(mut scroll) = scrolls.single_mut() else { return; };
        let first = scene::first_option(scroll.y);
        for (node, click, filter, clip, activation) in &choices {
            // 原生轨道可能先于虚拟行换绑更新位置，旧行的释放不能提交新动作。
            if open.first != Some(first) || node.display == Display::None || !click.is_changed() || !click.is_clicked() {
                continue;
            }
            match (&open.kind, filter, clip, activation) {
                (PopupKind::Filter(_), Some(filter), _, _) => {
                    browser.set_type_filter(filter.0, &mut files, &mut catalog);
                    popup.open = None;
                    return;
                }
                (PopupKind::Activation, _, _, Some(choice)) => {
                    if let Some(settings) = project_input.as_deref_mut()
                        && !choice.selected(settings.file_activation)
                    {
                        choice.apply(&mut settings.file_activation);
                    }
                    popup.open = None;
                    return;
                }
                (PopupKind::Clips(source), _, Some(clip), _) => {
                    let index = catalog.animation_clips(&source.path).get(first + clip.slot)
                        .map(|clip| clip.index).filter(|index| Some(*index) == clip.clip_index);
                    if let Some(index) = index
                        && let Some(OpenPopup { kind: PopupKind::Clips(source), .. }) = popup.open.take()
                    {
                        // 先关闭遮罩，下一静默帧再交给原预览输入门。
                        popup.picked = Some((source, index));
                    }
                    return;
                }
                _ => {}
            }
        }
        let inside = panel.iter().any(RelativeCursorPosition::cursor_over);
        // 轨道在浮层内。按住滑块时保持菜单和外层输入捕获，外部点击仍关闭。
        if mouse.just_pressed(MouseButton::Left) && !inside {
            popup.open = None;
        } else if inside && delta.is_finite() && delta != 0.0 {
            scroll.y += delta;
        }
        return;
    }
    if !gate.available(&editor) { return; }
    if let Some((anchor, _, activation)) = triggers.iter().find(|(_, click, _)| click.is_clicked()) {
        let kind = if activation {
            project_input.is_some().then_some(PopupKind::Activation)
        } else {
            files.project_root().map(|root| PopupKind::Filter(FilterScope {
                view: browser.view, root: root.to_path_buf(), context: files.source_context(),
            }))
        };
        popup.open = kind.map(|kind| OpenPopup::new(anchor, kind));
        return;
    }
    for (anchor, button, click) in &expanders {
        let Some(binding) = button.0.filter(|_| click.is_clicked()) else { continue; };
        let Some(entry_index) = binding.index else { continue; };
        let Some(entry) = catalog.entries.get(entry_index) else { continue; };
        let source = ClipSource { revision: binding.revision, viewport_revision: binding.viewport_revision,
            entry_index, path: entry.asset_path.clone() };
        if source.current(&browser, &catalog) && viewport.is_current(&catalog)
            && !catalog.animation_clips(&source.path).is_empty()
        {
            popup.open = Some(OpenPopup::new(anchor, PopupKind::Clips(source)));
            break;
        }
    }
}

pub(super) fn publish_clip(
    gate: BrowserInputGate,
    editor: Res<SceneEditorState>,
    browser: Res<ProjectBrowserState>,
    catalog: Res<EditorAssetCatalog>,
    viewport: AssetViewport,
    mut popup: ResMut<ProjectBrowserPopup>,
    mut requests: Option<ResMut<Messages<PickProjectAnimationClip>>>,
) {
    let Some((source, _)) = popup.picked.as_ref() else { return; };
    if !gate.context_available(&editor) || !source.current(&browser, &catalog) || !viewport.is_current(&catalog) {
        popup.picked = None;
        return;
    }
    if popup.owns_mouse() || !gate.available(&editor) { return; }
    if let Some((source, clip_index)) = popup.picked.take()
        && let Some(requests) = requests.as_mut()
    {
        requests.write(PickProjectAnimationClip { asset_path: source.path, clip_index, target: None });
    }
}
