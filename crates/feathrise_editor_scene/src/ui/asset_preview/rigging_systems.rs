//! 原按钮消费、后台结果采用和固定行池表现；绑定本身不进入主帧。

use std::sync::atomic::Ordering;

use bevy::{prelude::*, tasks::futures::check_ready};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_glb_model::rigging::{BlenderLocator, RigBackend, RigReference, RiggingOperations};
use feathrise_editor_ui::{EditorButtonClick, EditorChecked, localization::EditorLocale};

use super::{
    super::{AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, OpenAssetPreview, PickProjectAnimationClip,
        animation::{AnimationEditorState, PreviewRigAnimation}, workspace},
    context::{Candidate, Context},
    resources::*,
    scene::{RigMotionHost, RigOnly, RigToolHost},
    types::*,
};
use crate::{
    resources::{EditorAssetCatalog, EditorTextInputGuard, SceneEditorLayoutState, SceneEditorState},
    ui::{file_manager::{FileManagerState, OpenAnimationPicker, ProjectMotionTarget},
        project_browser::ProjectBrowserState, theme as colors,
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState},
};

pub(super) fn pick_project_animation(
    mut picks: MessageReader<PickProjectAnimationClip>,
    mut contexts: ParamSet<(Context, (
        ResMut<SceneEditorSidebarState>,
        Option<ResMut<SceneEditorLayoutState>>,
        ResMut<SceneEditorState>,
        ResMut<AssetPreviewWorkspace>,
        ResMut<VegetationPresetEditorState>,
    ))>,
    state: Res<RiggingState>,
    text: Res<EditorTextInputGuard>,
    navigation: Res<AssetPreviewNavigation>,
    preview: Res<AssetPreviewState>,
    mut animation: ResMut<AnimationEditorState>,
    mut rig_preview: MessageWriter<PreviewRigAnimation>,
    files: Option<Res<crate::ui::file_manager::browser::BrowserSessions>>,
    mut manager: Option<ResMut<FileManagerState>>,
) {
    let Some(pick) = picks.read().last() else { return; };
    let context = contexts.p0();
    let file_window = files.as_ref().is_some_and(|files| files.accepts_clip(&pick.asset_path, pick.clip_index));
    if !context.can_pick_project_animation(file_window) || state.owns_mouse() || text.block_shortcuts {
        return;
    }
    if let Some(target) = &pick.target {
        // 选择窗只向打开时的模型提交。目标失效不能转入普通文件的后备打开流程。
        if !file_window || context.motion_target().as_ref() != Some(target) {
            return;
        }
    }
    let root = context.asset_root().to_path_buf();
    if root.as_os_str().is_empty() {
        return;
    }
    let source = super::super::animation::checked_clip_path(&root, &pick.asset_path);
    let role = context.active_tab_id().zip(context.candidate())
        .filter(|(_, candidate)| candidate.entry == Entry::Skinned)
        .map(|(tab, candidate)| PreviewRigAnimation {
            model_path: candidate.path.to_owned(),
            animation_path: pick.asset_path.clone(),
            clip_index: pick.clip_index,
            host_path: candidate.path.to_owned(),
            host_generation: candidate.generation,
            host_tab: tab,
            asset_root: root.clone(),
            // 目录索引可能刚采用同路径的新文件，不能沿用旧的只读动画文档。
            recheck_source: true,
        });
    if pick.target.is_some() && role.is_none() { return; }
    let (mut sidebar, layout, mut editor, mut media, mut workspaces) = contexts.p1();
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            editor.status = error;
            return;
        }
    };
    let properties_path = if let Some(role) = role {
        let path = role.host_path.clone();
        animation.cancel_directory_pick();
        // 选择动作不改变当前角色标签，原接收系统继续验证角色与工程身份。
        rig_preview.write(role);
        path
    } else {
        if let Err(error) = workspace::expand(&mut media, &mut workspaces, &pick.asset_path, &preview, &navigation) {
            editor.status = error;
            return;
        }
        let tab = media.expanded.as_ref().expect("原 GLB 打开已激活媒体标签").id;
        animation.queue_directory_pick(root, source, tab, pick.clip_index);
        pick.asset_path.clone()
    };
    editor.selected_asset = Some(properties_path);
    sidebar.reveal_asset_properties();
    if let Some(mut layout) = layout {
        layout.inspector_visible = true;
    }
    if let (Some(target), Some(manager)) = (&pick.target, manager.as_mut()) {
        manager.finish_animation_picker(target);
    }
}

pub(super) fn actions(
    operations: Res<RiggingOperations>,
    settings: Res<EditorSettings>,
    mut contexts: ParamSet<(Context, (
        ResMut<SceneEditorSidebarState>,
        Option<ResMut<SceneEditorLayoutState>>,
        ResMut<SceneEditorState>,
        ResMut<AssetPreviewWorkspace>,
        ResMut<VegetationPresetEditorState>,
    ))>,
    mut state: ResMut<RiggingState>,
    buttons: Query<(&RigAction, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut open: MessageWriter<OpenAssetPreview>,
    navigation: Res<AssetPreviewNavigation>,
    catalog: Option<Res<EditorAssetCatalog>>,
    browser: Option<Res<ProjectBrowserState>>,
    manager: Option<Res<FileManagerState>>,
    mut pickers: Option<ResMut<Messages<OpenAnimationPicker>>>,
    preview: Res<AssetPreviewState>,
    reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
) {
    let action = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then_some(*action));
    if matches!(action, Some(RigAction::Manual(_))) { return; }
    let requested = reveal.as_ref().and_then(|reveal| reveal.ready_tool.as_ref())
        .filter(|(_, tool)| matches!(tool, crate::ui::gltf_browser::SourceTool::RigOrWeights(_)));
    if action.is_none() && requested.is_none() { return; }
    let context = contexts.p0();
    let Some(source) = context.candidate() else {
        return;
    };
    // 已有蒙皮时由权重入口处理同一个请求，绝不能误触发“选择动作文件”。
    let launch = requested.is_some_and(|(file, _)| source.entry == Entry::Unskinned
        && context.active_tab_id() == Some(file.tab) && source.generation == file.generation
        && source.path == file.path && source.root == file.asset_root);
    let Some(action) = action.or_else(|| launch.then_some(RigAction::Launch)) else { return; };
    if (action == RigAction::Launch && !launch && context.preview.sidebar_model_tools_hidden)
        || !context.can_input()
        || context
            .mouse_guard
            .as_ref()
            .is_some_and(|guard| guard.blocked())
        || state.owns_mouse()
    {
        return;
    }
    let central = context.central();
    let session = current_session(&state, source, context.preview.scene_tool_active());
    let has_motion = source.entry == Entry::Skinned;
    let motion_page = central && has_motion;
    let motion_shown = motion_page && context.motion_properties_shown();
    if action == RigAction::ChooseProjectMotion || (action == RigAction::Launch && has_motion) {
        let from_properties = action == RigAction::ChooseProjectMotion;
        if from_properties != motion_shown {
            return; // 属性与侧栏备用入口只接受来自实际可见位置的点击。
        }
        let (Some(manager), Some(pickers)) = (manager.as_ref(), pickers.as_mut()) else { return; };
        let root = source.root.to_path_buf();
        let path = source.path.to_owned();
        let generation = source.generation;
        let folder = catalog.as_ref().filter(|_| browser.as_ref().is_some_and(|browser| browser.assets_visible()))
            .map_or("", |catalog| catalog.current_folder.as_str());
        let directory = crate::ui::external_files::platform_path(&root.join(folder));
        let active_tab = context.active_tab_id();
        // 小预览沿原标签流程打开同一模型后再冻结身份，文件窗的候选点击不更换模型。
        let tab = if let Some(tab) = active_tab {
            tab
        } else {
            let (mut sidebar, layout, mut editor, mut media, mut workspace) = contexts.p1();
            if let Err(error) = workspace::expand(&mut media, &mut workspace, &path, &preview, &navigation) {
                editor.status = error;
                return;
            }
            editor.selected_asset = Some(path.clone());
            sidebar.reveal_asset_properties();
            if let Some(mut layout) = layout { layout.inspector_visible = true; }
            media.expanded.as_ref().expect("已打开当前模型标签").id
        };
        pickers.write(OpenAnimationPicker {
            context: manager.service_context(),
            directory,
            target: ProjectMotionTarget { asset_root: root, path, generation, tab },
        });
        return;
    }
    if action == RigAction::Launch && state.work.is_none() {
        state.manual = None;
        if state.session.as_ref().is_some_and(|session| session.matches(source)) {
            state.panel_open = true;
        } else {
            inspect(&mut state, source, *operations, blender_locator(&settings));
        }
        if !central {
            // 原侧栏可以启动工作流；同一模型移入中央标签后有更大的关节编辑画布。
            open.write(OpenAssetPreview {
                path: source.path.to_owned(),
            });
        }
        let picking_reference = state.session.as_ref().is_some_and(Session::reference_mode);
        let mounted = context.preview.scene_tool_active();
        let target = (picking_reference && !mounted).then(|| source.path.to_owned());
        let (mut sidebar, layout, mut editor, ..) = contexts.p1();
        // 绑骨另存新文件，清除进入源模型工具时的通用写回提示。
        if mounted { editor.status.clear(); }
        if let Some(target) = target {
            editor.selected_asset = Some(target);
            sidebar.reveal_asset_properties();
        }
        if picking_reference {
            sidebar.navigator = EditorNavigatorTab::Assets;
        }
        if central {
            sidebar.rigging_available = true;
            sidebar.right = EditorRightSidebarTab::Rigging;
        }
        if let Some(mut layout) = layout {
            // 绑骨的两个侧栏恢复到原工作布局，预览继续使用同一个画布。
            if let Some((content, _)) = layout.focus_restore.take() {
                layout.content_visible = content;
            }
            layout.inspector_visible = true;
            layout.content_visible |= picking_reference;
        }
        return;
    }
    if motion_page || !context.rigging_sidebar_shown() {
        return;
    }
    if action == RigAction::Close && session.is_some() {
        state.cancel_work();
        state.panel_open = false;
        let mounted = context.preview.scene_tool_active();
        let (mut sidebar, ..) = contexts.p1();
        if mounted {
            sidebar.navigator = EditorNavigatorTab::SceneTree;
            sidebar.reveal_scene_properties();
        } else {
            sidebar.reveal_properties();
        }
        return;
    }
    if session.is_none() || state.work.is_some() {
        return;
    }
    let backend = state.backend;
    let session = state.session.as_mut().expect("已核对当前绑骨会话");
    match action {
        RigAction::Retry => inspect(&mut state, source, *operations, blender_locator(&settings)),
        RigAction::SwitchBackend => {
            state.backend = match state.backend {
                RigBackend::Native => RigBackend::Blender,
                RigBackend::Blender => RigBackend::Native,
            };
            inspect(&mut state, source, *operations, blender_locator(&settings));
        }
        RigAction::ResetMarks => {
            if let Some(draft) = &mut session.draft {
                draft.points.clone_from(&draft.suggested);
                draft.selected = None;
            }
        }
        RigAction::ToggleMirror if session.draft.is_some() => {
            state.independent_markers = !state.independent_markers;
        }
        RigAction::UseHumanoid if backend == RigBackend::Native => session.use_humanoid(),
        RigAction::Bind if session.reference_ready(backend) => {
            let Some(draft) = &session.draft else {
                return;
            };
            let reference = session.reference_path.clone()
                .map_or(RigReference::Humanoid, RigReference::File);
            let input = draft.input.clone();
            let landmarks = draft.points.clone();
            let locate_blender = blender_locator(&settings);
            session.error = None;
            session.notice = Notice::Binding;
            state.work = Some(Work::start_async(Some(source.key()), move |cancel| async move {
                Completion::Binding(input.bind(reference, landmarks, locate_blender, cancel).await)
            }));
        }
        _ => {}
    }
}

pub(super) fn retire_animation_picker(
    context: Context,
    mut manager: Option<ResMut<FileManagerState>>,
) {
    let Some(manager) = manager.as_mut() else { return; };
    if !manager.windows.iter().any(|window| window.is_animation_picker()) { return; }
    let target = context.motion_target();
    manager.close_stale_animation_picker(|current| super::super::documents::cinematic::is_path(&current.path)
        || super::super::documents::animation_controller::is_path(&current.path) || target.as_ref() == Some(current));
}

pub(super) fn sync_sidebar(
    mut commands: Commands,
    mut contexts: ParamSet<(Context, ResMut<SceneEditorSidebarState>)>,
    state: Res<RiggingState>,
    tool_host: Query<Entity, With<RigToolHost>>,
    mut motion_host: Query<(Entity, &mut Node), With<RigMotionHost>>,
    panels: Query<(Entity, &ChildOf), With<RigPanel>>,
) {
    let (available, motion, owns_properties, receipt) = {
        let context = contexts.p0();
        let source = context.central().then(|| context.candidate()).flatten();
        let session = source.and_then(|source| current_session(&state, source, context.preview.scene_tool_active()));
        let motion = source.is_some_and(|source| source.entry == Entry::Skinned);
        let manual = state.manual_active(&context.preview);
        (manual || session.is_some() && !motion, motion, context.owns_properties(), motion && session.is_some())
    };
    if let (Ok((host, mut node)), Ok(tool), Ok((entity, parent))) =
        (motion_host.single_mut(), tool_host.single(), panels.single())
    {
        let display = if motion && owns_properties { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        // 发布回执与警告独占整行，避免旁边的权重按钮把说明挤成窄列并拉高按钮。
        let width = if receipt { percent(100) } else { Val::Auto };
        if node.width != width { node.width = width; }
        let wanted = if motion { host } else { tool };
        if parent.parent() != wanted {
            // 生成成功后将文件回执和动作入口移入当前模型的属性页。
            commands.entity(entity).insert(ChildOf(wanted));
        }
    }
    let mut sidebar = contexts.p1();
    let tool_selected = available && matches!(sidebar.right,
        EditorRightSidebarTab::Tools | EditorRightSidebarTab::Environment);
    if sidebar.rigging_available == available && !tool_selected {
        return; // 作者可切到属性查看，稳定会话不抢回右栏。
    }
    let open_session = !sidebar.rigging_available && available;
    sidebar.rigging_available = available;
    if open_session || tool_selected {
        sidebar.right = EditorRightSidebarTab::Rigging;
    } else if !available && sidebar.right == EditorRightSidebarTab::Rigging {
        if motion && owns_properties {
            sidebar.reveal_asset_properties();
        } else {
            sidebar.right = sidebar.left.work_page();
        }
    }
}

fn current_session<'a>(state: &'a RiggingState, source: Candidate<'_>, mounted: bool) -> Option<&'a Session> {
    // 场景不自动切到生成文件，原面板继续显示该次发布的文件名与警告。
    state.session.as_ref().filter(|session| state.panel_open && (session.matches(source)
        || mounted && session.result.is_some() && source.same_generation(&session.source)))
}

fn blender_locator(settings: &EditorSettings) -> BlenderLocator {
    // 检测与生成各读取当次的个人路径，调整 Blender 后可继续使用已经校正的关节点。
    let saved = settings.blender_executable.clone();
    Box::new(move || crate::authoring::find_blender_executable(saved.as_deref()))
}

fn inspect(state: &mut RiggingState, source: Candidate<'_>, operations: RiggingOperations, locate_blender: BlenderLocator) {
    let key = source.key();
    let mut next = Session::new(key.clone());
    if let Some(previous) = state.session.as_ref()
        && previous.reference_mode() && previous.matches(source)
    {
        // 更换后端或重查时重新验证同一显式选择，切模型时从空选择开始。
        next.reference_path.clone_from(&previous.reference_path);
    }
    let previous = state.session.replace(next);
    let backend = state.backend;
    state.panel_open = true;
    state.work = Some(Work::start_async(Some(key.clone()), move |cancel| async move {
        // 旧目录可能很大，移动所有权后在原单飞槽释放。
        drop(previous);
        Completion::Inspection(
            (operations.inspect)(key.root, key.path, backend, locate_blender, cancel)
                .await
                .map(|inspection| {
                    let has_reference = backend == RigBackend::Native
                        || inspection.animations.iter().any(|asset| asset.can_reference);
                    (inspection, has_reference)
                }),
        )
    }));
}

/// 生成结果使用独立标签。新标签继承校正时的取景，已打开过的结果保留自己的视角。
fn open_generated_model(
    media: &mut AssetPreviewWorkspace,
    workspace: &mut VegetationPresetEditorState,
    path: &str,
    preview: &AssetPreviewState,
    navigation: &AssetPreviewNavigation,
) -> Result<(), String> {
    let previous = media.next_tab;
    workspace::expand(media, workspace, path, preview, navigation)?;
    if media.next_tab != previous && let Some(entry) = &mut media.expanded {
        entry.remember(navigation);
    }
    Ok(())
}

pub(super) fn poll(
    mut contexts: ParamSet<(Context, (
        ResMut<AssetPreviewWorkspace>,
        ResMut<VegetationPresetEditorState>,
        ResMut<SceneEditorState>,
        ResMut<SceneEditorSidebarState>,
    ))>,
    preview: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
    mut state: ResMut<RiggingState>,
    mut catalog: Option<ResMut<EditorAssetCatalog>>,
) {
    if state.work.is_none() {
        return;
    }
    let context = contexts.p0();
    let source = context.candidate();
    let panel_open = state.panel_open;
    let Some(work) = &mut state.work else {
        return;
    };
    let current = panel_open
        && work
            .source
            .as_ref()
            .is_some_and(|key| source.is_some_and(|source| source.same_generation(key)));
    if !current {
        work.cancelled.store(true, Ordering::Release);
    }
    let Some(completion) = check_ready(&mut work.task) else {
        return;
    };
    let work = state.work.take().expect("完成值属于当前单飞槽");
    if matches!(completion, Completion::Disposed) {
        return;
    }
    let Some(session) = &mut state.session else {
        retire(&mut state, completion);
        return;
    };
    if !current || work.cancelled.load(Ordering::Acquire) {
        if work.source.as_ref() == Some(&session.source) {
            session.notice = Notice::Cancelled;
        }
        retire(&mut state, completion);
        return;
    }
    match completion {
        Completion::Inspection(Ok((inspection, has_reference))) => {
            if !LANDMARKS.iter().all(|(key, _)| {
                inspection
                    .landmarks
                    .get(*key)
                    .is_some_and(|point| Vec3::from_array(*point).is_finite())
            }) {
                failure(session, "关节点结果缺失或坐标无效".into());
                return;
            }
            session.notice = if has_reference {
                Notice::Review
            } else {
                Notice::NoReference
            };
            session.animations = inspection.animations;
            session.resolve_reference();
            session.warnings = inspection.warnings;
            session.draft = Some(MarkerDraft {
                input: inspection.input,
                suggested: inspection.landmarks.clone(),
                frame: RigFrame::from_landmarks(&inspection.landmarks),
                points: inspection.landmarks,
                selected: None,
            });
        }
        Completion::Binding(Ok(prepared)) => {
            let (joints, vertices) = (prepared.joints, prepared.vertices);
            session.notice = Notice::Publishing;
            // 只有仍与当前模型代次一致的完整阶段结果才可请求原子发布。
            state.work = Some(Work::start(work.source, move |cancel| {
                Completion::Publish {
                    result: prepared.publish(cancel),
                    joints,
                    vertices,
                }
            }));
        }
        Completion::Publish {
            result: Ok(published),
            joints,
            vertices,
        } => {
            let parent = published
                .path
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            if let Some(catalog) = &mut catalog
                && catalog.current_folder == parent
                && catalog.pending_reveal_revision().is_none()
            {
                // 原目录刷新不改选中资产；作者已经换目录或发起定位时，保留其最新浏览意图。
                catalog.requested_revision = catalog.requested_revision.wrapping_add(1);
            }
            session.result = Some(published.path.clone());
            session.warnings = published.warnings;
            session.draft = None;
            session.notice = Notice::Saved { joints, vertices };
            // 只有独立模型标签跟随生成文件。场景保留摆放引用，避免把原件替换成新模型。
            if !context.preview.scene_tool_active() && context.owns_properties() {
                let (mut media, mut workspace, mut editor, mut sidebar) = contexts.p1();
                if let Err(error) = open_generated_model(&mut media, &mut workspace, &published.path, &preview, &navigation) {
                    editor.status = format!("{} · {error}", published.path);
                    return;
                }
                editor.selected_asset = Some(published.path);
                sidebar.reveal_asset_properties();
            }
        }
        Completion::Inspection(Err(error))
        | Completion::Binding(Err(error))
        | Completion::Publish {
            result: Err(error), ..
        } => failure(session, error),
        Completion::Disposed => {}
    }
}

fn retire(state: &mut RiggingState, completion: Completion) {
    state.work = Some(Work::start(None, move |_| {
        drop(completion);
        Completion::Disposed
    }));
}

fn failure(session: &mut Session, error: String) {
    warn!("自动绑骨后台任务失败：{error}");
    session.notice = Notice::Failed;
    session.error = Some(error.chars().take(320).collect());
}

pub(super) fn present(
    context: Context,
    state: Res<RiggingState>,
    locale: Option<Res<EditorLocale>>,
    mut nodes: Query<
        (
            &mut Node,
            Option<&RigAction>,
            Has<RigPanel>,
            Has<ManualPanel>,
            Has<RigMarkerTools>,
            Has<RigOnly>,
            Option<&mut BackgroundColor>,
            Option<&mut EditorChecked>,
        ),
        (Or<(With<RigAction>, With<RigPanel>, With<ManualPanel>, With<RigMarkerTools>, With<RigOnly>)>, Without<RigText>),
    >,
    mut labels: Query<(&RigText, &mut Text, &mut Node)>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let candidate = context.candidate();
    let session = candidate.and_then(|source| current_session(&state, source, context.preview.scene_tool_active()));
    let has_motion = candidate.is_some_and(|source| source.entry == Entry::Skinned);
    let motion_page = context.central() && has_motion;
    let busy = state.work.is_some();
    let manual = state.manual.as_ref().filter(|tool| tool.matches(&context.preview));
    for (mut node, action, panel, manual_panel, marker_tools, rig_only, background, checked) in &mut nodes {
        if let Some(mut checked) = checked {
            checked.set_if_neq(EditorChecked(!state.independent_markers));
        }
        let show = if manual_panel {
            manual.is_some()
        } else if let Some(RigAction::Manual(action)) = action {
            match action {
                ManualAction::Open => context.central() && context.manual_path().is_some()
                    && !busy && !context.preview.sidebar_model_tools_hidden,
                ManualAction::FromMarkers => !busy && !motion_page && session.is_some(),
                ManualAction::Root | ManualAction::Close => manual.is_some(),
                _ => manual.is_some_and(|tool| tool.count() > 0),
            }
        } else if panel {
            // 工程动作入口直接进入属性首屏；绑骨专页继续使用完整控制面板。
            let padding = if motion_page { UiRect::ZERO } else { UiRect::all(px(6)) };
            let border = if motion_page { UiRect::ZERO } else { UiRect::all(px(1)) };
            if node.padding != padding { node.padding = padding; }
            if node.border != border { node.border = border; }
            if let Some(mut background) = background {
                background.set_if_neq(BackgroundColor(if motion_page { Color::NONE } else { colors::PANEL_BG_STRONG }));
            }
            motion_page || session.is_some()
        } else if rig_only {
            !motion_page
        } else if marker_tools {
            !motion_page && session.is_some_and(|session| session.draft.is_some())
        } else if action == Some(&RigAction::Launch) {
            !context.preview.sidebar_model_tools_hidden && candidate.is_some()
                && (has_motion || !busy) && !(motion_page && context.motion_properties_shown())
        } else if action == Some(&RigAction::ChooseProjectMotion) {
            motion_page
        } else if action == Some(&RigAction::Close) {
            session.is_some() && !motion_page
        } else {
            !motion_page && session.is_some_and(|session| match action {
                Some(RigAction::SwitchBackend) => !busy,
                Some(RigAction::UseHumanoid) => !busy && state.backend == RigBackend::Native
                    && session.reference_mode() && session.reference_path.is_some(),
                Some(RigAction::Retry) => {
                    !busy && (matches!(session.notice, Notice::Failed | Notice::NoReference | Notice::Cancelled)
                        || session.reference_path.is_some() && session.file().is_none())
                }
                Some(RigAction::ResetMarks) => !busy && session.draft.is_some(),
                Some(RigAction::ToggleMirror) => !busy && session.draft.is_some(),
                Some(RigAction::Bind) => {
                    !busy && session.draft.is_some() && session.reference_ready(state.backend)
                }
                _ => false,
            })
        };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    let selected = session.and_then(|s| s.draft.as_ref()).and_then(|draft| {
        let (key, name) = LANDMARKS[draft.selected?];
        Some((locale.text(name), draft.points.get(key)?))
    });
    for (kind, mut text, mut node) in &mut labels {
        let wanted = match (kind, session) {
            (RigText::Manual, _) => manual.map_or_else(String::new, |tool| tool.caption(locale)),
            (RigText::Launch, _) => locale
                .text(
                    if has_motion {
                        "rig.motion.choose_project"
                    } else {
                        "rig.launch"
                    },
                )
                .to_owned(),
            (RigText::Model, Some(session)) => session.source.path.clone(),
            (RigText::Close, _) => locale
                .text(if busy {
                    "rig.cancel"
                } else {
                    "rig.close"
                })
                .to_owned(),
            (RigText::Backend, _) => locale
                .text(match state.backend {
                    RigBackend::Native => "rig.backend.native",
                    RigBackend::Blender => "rig.backend.blender",
                })
                .to_owned(),
            (RigText::SwitchBackend, _) => locale.text(match state.backend {
                RigBackend::Native => "rig.switch.blender",
                RigBackend::Blender => "rig.switch.native",
            }).to_owned(),
            (RigText::MirrorHint, _) => locale.text(if state.independent_markers {
                "rig.mirror.independent"
            } else {
                "rig.mirror.hint"
            }).to_owned(),
            (RigText::Notice, Some(session)) => notice(locale, session),
            (RigText::Warning, Some(session)) => {
                session.warnings.first().map_or(String::new(), |warning| {
                    locale.format(
                        "rig.warning",
                        &[("message", warning.chars().take(180).collect())],
                    )
                })
            }
            (RigText::SelectedMarker, _) => selected.map_or_else(
                || locale.text("rig.marker.pick").to_owned(), |(name, _)| name.to_owned(),
            ),
            (RigText::Coordinates, _) => selected.map_or_else(
                || locale.text("rig.marker.help").to_owned(),
                |(_, [x, y, z])| format!("X  {x:.3}     Y  {y:.3}     Z  {z:.3}"),
            ),
            (RigText::Reference, Some(session)) => match (session.file(), &session.reference_path) {
                (Some(file), _) => file.path.clone(),
                // 检测未完成时不能把提前选好的文件误报为骨架不兼容。
                (None, Some(path)) if matches!(session.notice, Notice::Inspecting) => path.clone(),
                (None, Some(path)) => locale.format("rig.file.reference.incompatible", &[("file", path.clone())]),
                (None, None) if state.backend == RigBackend::Native => locale.text("rig.file.humanoid").to_owned(),
                (None, None) => locale.text("rig.file.reference.pick").to_owned(),
            },
            _ => String::new(),
        };
        if text.as_str() != wanted {
            **text = wanted;
        }
        if matches!(kind, RigText::Notice | RigText::Warning) {
            // 工程动作只为真实的生成回执和警告留出空间，普通模型的按钮紧跟标题。
            let display = if text.is_empty() { Display::None } else { Display::Flex };
            if node.display != display {
                node.display = display;
            }
        }
    }
}

fn notice(locale: EditorLocale, session: &Session) -> String {
    let key = match session.notice {
        Notice::Inspecting => "rig.status.inspecting",
        // 参考入口和校正说明各有固定位置，选好文件后不再要求重复选择。
        Notice::Review => return String::new(),
        Notice::Binding => "rig.status.binding",
        Notice::Publishing => "rig.status.publishing",
        Notice::NoReference => "rig.status.no_reference",
        Notice::Cancelled => "rig.status.cancelled",
        Notice::Failed => {
            return locale.format(
                "rig.status.error",
                &[("message", session.error.clone().unwrap_or_default())],
            );
        }
        Notice::Saved { joints, vertices } => {
            return locale.format(
                "rig.status.saved",
                &[
                    ("file", session.result.clone().unwrap_or_default()),
                    ("joints", joints.to_string()),
                    ("vertices", vertices.to_string()),
                ],
            );
        }
    };
    locale.text(key).to_owned()
}

#[test]
fn scene_rigging_keeps_its_receipt_only_on_the_original_mount() {
    let source = Candidate { root: std::path::Path::new("assets"), path: "models/actor.glb",
        generation: 3, entry: Entry::Unskinned };
    let mut state = RiggingState::default();
    let mut session = Session::new(source.key());
    session.result = Some("models/actor_rigged.glb".into());
    state.session = Some(session);
    state.panel_open = true;
    assert!(current_session(&state, source, true).is_some());
    assert!(current_session(&state, source, false).is_none());
    assert!(current_session(&state, Candidate { generation: 4, ..source }, true).is_none());
    state.panel_open = false;
    assert!(current_session(&state, source, true).is_none());
}

#[test]
fn generated_model_preserves_the_original_tab_and_view() {
    let mut media = AssetPreviewWorkspace::default();
    let mut workspace = VegetationPresetEditorState::default();
    let mut preview = AssetPreviewState::default();
    let mut navigation = AssetPreviewNavigation::default();
    preview.selected_path = Some("source.glb".into());
    workspace::expand(&mut media, &mut workspace, "source.glb", &preview, &navigation).unwrap();
    let original = media.expanded.as_ref().unwrap().id;
    media.central_active = true;
    media.restore_view = false;
    navigation.view.extent = 5.0;
    navigation.framed = true;
    open_generated_model(&mut media, &mut workspace, "result.glb", &preview, &navigation).unwrap();
    let generated = media.expanded.as_ref().unwrap();
    assert_eq!(generated.path, "result.glb");
    assert_ne!(generated.id, original);
    assert_eq!(generated.view, navigation.view);
    assert!(generated.framed && media.restore_view);
    assert_eq!(media.parked.len(), 1);
    let source = &media.parked[0];
    assert_eq!(source.id, original);
    assert_eq!(source.path, "source.glb");
    assert_eq!(source.view, navigation.view);
    assert_eq!(source.return_tab, generated.return_tab);
}
