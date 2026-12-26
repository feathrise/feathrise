//! 绑定、校正和发布使用单个后台任务槽，只有活动模型能够采用回执。
use std::sync::atomic::Ordering;

use bevy::{prelude::*, tasks::futures::check_ready};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_glb_model::rigging::{BlenderLocator, RigBackend, RigReference, RiggingOperations};
use feathrise_editor_ui::{EditorButtonClick, EditorChecked, localization::EditorLocale};

use feathrise_editor_ui::colors;
use feathrise_editor_scene_model::{
    rigging::{Context, RigWorkspaceAction, RigPublished},
    sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState},
};
use super::{resources::*, types::*, scene::{RigMotionHost, RigOnly, RigToolHost}};

pub(super) fn actions(
    operations: Res<RiggingOperations>,
    settings: Res<EditorSettings>,
    mut contexts: ParamSet<(Context, ResMut<SceneEditorSidebarState>)>,
    mut state: ResMut<RiggingState>,
    buttons: Query<(&RigAction, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut host: MessageWriter<RigWorkspaceAction>,
) {
    let action = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then_some(*action));
    if matches!(action, Some(RigAction::Manual(_))) { return; }
    let context = contexts.p0();
    if action.is_none() && !context.host.requested { return; }
    let Some(source) = context.candidate() else {
        return;
    };
    // 已有蒙皮时由权重入口处理同一个请求，绝不能误触发“选择动作文件”。
    let launch = context.host.requested && source.entry == Entry::Unskinned;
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
        host.write(RigWorkspaceAction::Motion {
            root: source.root.to_path_buf(), path: source.path.to_owned(),
            generation: source.generation, active_tab: context.active_tab_id(),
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
        host.write(RigWorkspaceAction::Launch {
            path: source.path.to_owned(), mounted: context.preview.scene_tool_active(),
            picking_reference: state.session.as_ref().is_some_and(Session::reference_mode), central,
        });
        return;
    }
    if motion_page || !context.rigging_sidebar_shown() {
        return;
    }
    if action == RigAction::Close && session.is_some() {
        state.cancel_work();
        state.panel_open = false;
        let mounted = context.preview.scene_tool_active();
        let mut sidebar = contexts.p1();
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
    Box::new(move || feathrise_editor_file_access::find_blender_executable(saved.as_deref()))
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

pub(super) fn poll(
    context: Context,
    mut state: ResMut<RiggingState>,
    mut file: MessageWriter<RigPublished>,
) {
    if state.work.is_none() {
        return;
    }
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
            session.result = Some(published.path.clone());
            session.warnings = published.warnings;
            session.draft = None;
            session.notice = Notice::Saved { joints, vertices };
            // 在原件与代次复核通过的同一帧交给场景，原有工作台决定标签与目录刷新。
            file.write(RigPublished { path: published.path,
                follow: !context.preview.scene_tool_active() && context.owns_properties() });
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
                ManualAction::Root => manual.is_some_and(|tool| !tool.collections_open),
                ManualAction::Extrude => manual.is_some_and(|tool| !tool.collections_open && tool.count() > 0),
                ManualAction::RestPanel => manual.is_some_and(|tool| tool.structure || tool.collections_open),
                ManualAction::Collections | ManualAction::Close => manual.is_some(),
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
            (RigText::Manual, _) => manual.map_or_else(String::new, |tool| super::manual::caption(tool, locale)),
            (RigText::Collection, _) => manual.filter(|tool| tool.collections_open)
                .map_or_else(String::new, |tool| super::collections::caption(tool, locale)),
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
fn rigging_controls_share_workspace_resources() {
    use bevy::ecs::system::{IntoSystem, System};
    let mut world = World::new();
    IntoSystem::into_system(present).initialize(&mut world);
    IntoSystem::into_system(actions).initialize(&mut world);
    IntoSystem::into_system(poll).initialize(&mut world);
    IntoSystem::into_system(super::manual::input).initialize(&mut world);
    IntoSystem::into_system(super::humanoid::input).initialize(&mut world);
}
