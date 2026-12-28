//! 两份动作从原内容行合入蒙皮角色，通过原窗口按钮撤销、保存、另存并播放磁盘目标。

use super::*;
use feathrise_editor_animation_model::request::{GlbContentDropTarget, GlbTreeSelection};

const SOURCES: [&str; 2] = ["scene/motion-a.glb", "scene/motion-b.glb"];
const TARGET: &str = "scene/actor.glb";
const REOPENED: &str = "independent/actor.glb";
const HEALTH: &str = "scene/asset-health.glb";

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Source,
    Pick,
    OpenTimeline,
    StartSourcePlayback,
    CheckPickedPlayback,
    PickedImage,
    Copy,
    Drag,
    ConfirmName,
    OpenTarget,
    Target,
    Paste,
    Wait,
    EnterEdit,
    Undo,
    Redo,
    Save,
    SelectExport,
    Inspect,
    Selected,
    Dependency,
    DependencyImage,
    CloseDependencies,
    Closed,
    Export,
    Confirm,
    Read,
    Reopen,
    SelectPlaybackClip,
    OpenPlaybackClip,
    StartPlayback,
    Play,
    Image,
    HealthSource,
    HealthPick,
    HealthCheck,
    HealthFirst,
    HealthSecond,
    HealthReport,
    HealthLocate,
    HealthVerify,
    HealthLocated,
}

#[derive(Resource, Default)]
struct Probe {
    step: Step,
    fresh: bool,
    index: usize,
    read: Option<Task<Result<Value, String>>>,
    first_pose: Option<(f32, Vec3)>,
    playback_generation: Option<u64>,
    drag: Option<(Entity, bevy::math::DVec2, bevy::math::DVec2, u8)>,
    scroll_before: Option<f32>,
}

pub(super) fn start(world: &mut World) -> Result<(), String> {
    world.init_resource::<Probe>();
    reveal_asset(world, SOURCES[0])
}

pub(super) fn reopen(world: &mut World) -> Result<(), String> {
    world.insert_resource(Probe { step: Step::Reopen, fresh: true, ..default() });
    reveal_asset(world, REOPENED)
}

pub(super) fn advance(
    world: &mut World,
    fixture: &mut Fixture,
    paths: &Paths,
) -> Result<bool, String> {
    world.resource_scope(|world, mut probe: Mut<Probe>| step(world, &mut probe, fixture, paths))
}

fn step(
    world: &mut World,
    probe: &mut Probe,
    fixture: &mut Fixture,
    paths: &Paths,
) -> Result<bool, String> {
    let author = world.resource::<AnimationEditorState>();
    let active = author
        .active
        .as_ref()
        .is_some_and(|p| *p == paths.assets.join(TARGET));
    let count = author.active_document().map(|d| d.clips.len());
    let busy = author.busy();
    let reopened = author.active.as_ref() == Some(&paths.assets.join(REOPENED));
    let clean = author.current().is_some_and(|s| !s.dirty());
    let exported = author.selection_written;
    let generation = author.model_generation.as_ref().map(|(_, generation)| *generation);
    let playback_ready = reopened && !busy && author.current().is_some_and(|s| !s.source_changed);
    let needs_clip = author.current().is_some_and(|s| s.clip != 1);
    let status = author.status.clone();
    let before = probe.step;
    let click = |world: &mut World, fixture: &mut Fixture, name: &str| {
        let button = bridge::composition_button(world, name);
        click_property_button(world, fixture, name, button)
    };
    let caption = |world: &mut World| {
        let entity = bridge::composition_button(world, "dependency-caption")?;
        world.get::<Text>(entity).map(|text| text.to_string())
    };
    let playback_control = |world: &mut World, fixture: &mut Fixture, action| {
        let button = bridge::original_button(world, action);
        click_property_button(world, fixture, &format!("Click{action:?}"), button)
    };
    match before {
        Step::Source if expanded_model_ready(world, SOURCES[probe.index]) => {
            if crate::standalone::validation_fixture::open_scene_tree(world)? { probe.step = Step::Pick; }
        }
        Step::Pick if click_tree_item(world, fixture, ContentKind::Animation, 0)? => {
            probe.step = if probe.index == 0 {
                Step::OpenTimeline
            } else {
                Step::Drag
            };
        }
        Step::OpenTimeline if click(world, fixture, "open-clip")? => probe.step = Step::StartSourcePlayback,
        Step::StartSourcePlayback if playback_control(world, fixture, bridge::AnimationCommand::TogglePlayback)? => {
            probe.step = Step::CheckPickedPlayback;
        }
        Step::CheckPickedPlayback => {
            let Some(row) = tree_item(world, ContentKind::Animation, 0) else { return Ok(false); };
            let highlighted = world.get::<BackgroundColor>(row)
                .is_some_and(|color| color.0 == feathrise_editor_ui::colors::SELECT_BG);
            let author = world.resource::<AnimationEditorState>();
            let session = author.current().filter(|session| author.active.as_ref() == Some(&paths.assets.join(SOURCES[0]))
                && session.clip == 0 && session.position > 0.0 && author.playing);
            let pose_time = session.and_then(|session| world.resource::<PreviewRuntime>().published_pose.as_ref()
                .filter(|pose| pose.matches_session(session)).map(|pose| pose.time));
            // 检查原行的选中色与实际发布的播放帧，不能仅凭按钮内部输入宣称预览成功。
            if highlighted && let Some(time) = pose_time {
                fixture.created_clip_proof.as_mut().ok_or("原片段证明缺失")?["composition_pick"] = json!({
                    "source": SOURCES[0], "highlighted": true, "playing": true, "published_time": time,
                });
                capture_mode(world, "glb-content-picked.png")?;
                probe.step = Step::PickedImage;
            }
        }
        Step::PickedImage if mode_captured(world)? => probe.step = Step::Copy,
        Step::Drag => {
            let window = world
                .query_filtered::<Entity, With<PrimaryWindow>>()
                .single(world)
                .map_err(|e| e.to_string())?;
            if probe.drag.is_some() {
                // 已按下时继续发送缓存的指针轨迹，界面换绑不能让松键丢失。
                if crate::ui::file_manager_validation::drag(world, &mut probe.drag, window, None, Default::default()) {
                    probe.step = Step::ConfirmName;
                    trace(fixture, json!({"kind":"glb_composition", "step":"Drag", "status":status}));
                }
                return Ok(false);
            }
            let Some(source) = tree_item(world, ContentKind::Animation, 0) else {
                return Ok(false);
            };
            let Some((target, point)) = world
                .query::<(Entity, &GlbContentDropTarget, &UiGlobalTransform, &ComputedNode)>()
                .iter(world)
                .find_map(|(entity, tab, transform, layout)| {
                    (tab.0 == TARGET && !layout.is_empty())
                        .then_some((entity, transform.translation.as_dvec2()))
                })
            else {
                return Ok(false);
            };
            if !reveal_workspace_tab(world, fixture, window, target, &mut probe.scroll_before)? {
                return Ok(false);
            }
            trace(fixture, json!({"kind":"glb_composition_drag", "target_visible":true, "source_visible":true, "destination":[point.x,point.y]}));
            if let Some(origin) = crate::standalone::glb_tree_validation::caption_point(world, source) {
                probe.drag = Some((source, origin, point, 0));
            }
        }
        // 第二次是同名动作，拖放和粘贴均须通过同一确认面板，不能绕过作者选择。
        Step::ConfirmName if click(world, fixture, "p3-apply")? => probe.step = Step::Wait,
        Step::Copy if click(world, fixture, "copy")? => probe.step = Step::OpenTarget,
        Step::OpenTarget if status.contains("已复制所选动画") => {
            reveal_asset(world, TARGET)?;
            probe.step = Step::Target;
        }
        Step::Target if expanded_model_ready(world, TARGET) && active && !busy => {
            probe.step = Step::Paste
        }
        Step::Paste if click(world, fixture, "paste")? => probe.step = Step::Wait,
        Step::Wait if !busy && count == Some(probe.index + 1) => {
            if probe.index == 0 {
                probe.index = 1;
                reveal_asset(world, SOURCES[1])?;
                probe.step = Step::Source;
            } else {
                probe.step = Step::EnterEdit;
            }
        }
        Step::EnterEdit
            if click_animation_button(world, fixture, bridge::AnimationCommand::ToggleEditing)? =>
        {
            probe.step = Step::Undo
        }
        Step::Undo
            if !busy && click_document_button(world, fixture, EditorAction::Undo)? =>
        {
            probe.step = Step::Redo
        }
        Step::Redo
            // 按下与松开分帧，重做可以先于验收完成点击改变片段数。
            if (fixture.click.is_some() || (!busy && count == Some(1)))
                && click_document_button(world, fixture, EditorAction::Redo)? =>
        {
            probe.step = Step::SelectExport
        }
        Step::Save
            if (fixture.click.is_some() || (count == Some(2) && !busy && !clean && exported))
                && click_document_button(world, fixture, EditorAction::Save)? =>
        {
            probe.step = Step::Read
        }
        // 先从尚未保存的草稿导出，随后验证副本没有清掉目标的脏状态，再走原保存。
        Step::SelectExport if !busy && clean == probe.fresh && count == Some(2) && click_tree_item(world, fixture, ContentKind::Animation, 1)? => {
            probe.step = Step::Inspect
        }
        Step::Inspect if click(world, fixture, "dependencies")? => probe.step = Step::Selected,
        Step::Selected if !busy => {
            let Some(text) = caption(world) else { return Ok(false); };
            // 第二页的使用者也显示同一片段。按下翻页按钮后不能用新页覆盖第一条选区回执。
            if text.contains("主动选择 · animations[1] FixtureMotion_2") {
                fixture.created_clip_proof.as_mut().ok_or("缺少待检查的动画草稿")?["dependency_selection"] = json!(text);
                if click(world, fixture, "dependency-next")? { probe.step = Step::Dependency; }
            } else if fixture.click.is_some() && click(world, fixture, "dependency-next")? {
                probe.step = Step::Dependency;
            }
        }
        Step::Dependency => {
            let Some(text) = caption(world) else { return Ok(false); };
            if text.contains("accessors[") && text.contains("animations[") && text.contains("/samplers/") {
                // 以原属性区实际可见的名称、原编号和引用字段为据，仍须保留未保存的两个片段。
                if !(if probe.fresh { reopened } else { active }) || clean != probe.fresh || count != Some(2) {
                    return Err("只读依赖检查改变了动画草稿".into());
                }
                fixture.created_clip_proof.as_mut().ok_or("缺少依赖回执")?["dependency_user"] = json!(text);
                capture_mode(world, "glb-dependencies.png")?;
                probe.step = Step::DependencyImage;
            }
        }
        Step::DependencyImage if mode_captured(world)? => probe.step = Step::CloseDependencies,
        Step::CloseDependencies if click(world, fixture, "dependency-close")? => {
            probe.step = if probe.fresh { Step::Closed } else { Step::Export };
        }
        Step::Closed if caption(world).is_none() && !busy => {
            let session = world.resource::<AnimationEditorState>().current().ok_or("重开后动画文档缺失")?;
            if session.dirty() || session.cursor != 0 { return Err("新进程中的依赖检查产生了历史".into()); }
            return Ok(true);
        }
        Step::Export if click(world, fixture, "export")? => probe.step = Step::Confirm,
        Step::Confirm if click(world, fixture, "confirm")? => probe.step = Step::Save,
        Step::Read if probe.read.is_none() && !busy && clean && exported =>
        {
            let assets = paths.assets.clone();
            probe.read = Some(IoTaskPool::get().spawn(async move { read_outputs(&assets) }));
        }
        Step::Read if probe.read.is_some() => {
            if let Some(result) = probe.read.as_mut().and_then(check_ready) {
                fixture
                    .created_clip_proof
                    .as_mut()
                    .ok_or("原片段证明缺失")?["composition"] = result?;
                reveal_asset(world, REOPENED)?;
                probe.step = Step::Reopen;
            }
        }
        Step::Reopen if expanded_model_ready(world, REOPENED) && reopened && !busy && count == Some(2) => {
            if crate::standalone::validation_fixture::open_scene_tree(world)? {
                probe.step = if probe.fresh { Step::SelectExport } else { Step::SelectPlaybackClip };
            }
        }
        // 新标签默认收起时间轴，先通过真实树行选中第二片段，不能等待尚未显示的切段按钮。
        Step::SelectPlaybackClip => {
            if fixture.click.is_none() {
                if !playback_ready { return Ok(false); }
                probe.playback_generation = generation;
            }
            if click_tree_item(world, fixture, ContentKind::Animation, 1)? {
                probe.step = Step::OpenPlaybackClip;
            }
        }
        // 新文件的观察通知可能落在点树行、打开时间轴的按下和释放之间。先释放原点击，
        // 仅在同一路径换代且仍未切段时，等文件复核完再从原树重选，不能把发出点击当作切段成功。
        Step::OpenPlaybackClip | Step::StartPlayback if fixture.click.is_none() && needs_clip
            && generation != probe.playback_generation => {
            if playback_ready { probe.step = Step::SelectPlaybackClip; }
        }
        Step::OpenPlaybackClip if click(world, fixture, "open-clip")? => {
            probe.step = Step::StartPlayback;
        }
        Step::StartPlayback => {
            let editor = world.resource::<AnimationEditorState>();
            let Some(session) = editor.current().filter(|s| reopened && s.clip == 1) else { return Ok(false); };
            let ready = !busy && !session.source_changed && world.resource::<PreviewRuntime>().published_pose.as_ref()
                .is_some_and(|pose| pose.matches_session(session));
            if (editor.playing && fixture.click.is_none()) || ((fixture.click.is_some() || ready)
                && playback_control(world, fixture, bridge::AnimationCommand::TogglePlayback)?) {
                probe.step = Step::Play;
            }
        }
        Step::Play => {
            let author = world.resource::<AnimationEditorState>();
            let Some(session) = author.current().filter(|_| reopened && !busy)
            else {
                return Ok(false);
            };
            // 文件观察器可在按下与松开间换代，原按钮会拒绝旧绑定。只在新绑定已就绪后重试。
            if session.clip != 1 || !author.playing {
                probe.step = if session.clip == 1 { Step::StartPlayback } else { Step::SelectPlaybackClip };
                return Ok(false);
            }
            let Some(pose) = world
                .resource::<PreviewRuntime>()
                .published_pose
                .as_ref()
                .filter(|p| p.matches_session(session))
            else {
                return Ok(false);
            };
            let track = session.document.clips[1]
                .channels
                .iter()
                .find(|c| c.node_name == "LeftForeArm" && c.path == "translation")
                .ok_or("导入的角色片段缺少夹具左前臂平移轨")?;
            let position = pose
                .local
                .get(track.node)
                .ok_or("左前臂姿势没有发布到目标关节")?
                .translation;
            let (first_time, first_position) =
                *probe.first_pose.get_or_insert((pose.time, position));
            if first_time != pose.time && !first_position.abs_diff_eq(position, 1e-5) {
                fixture.created_clip_proof.as_mut().ok_or("缺少落盘回执")?["composition"]["published_clip_times"] =
                    json!([first_time, pose.time]);
                capture_mode(world, "glb-content-composition.png")?;
                probe.step = Step::Image;
            }
        }
        Step::Image if mode_captured(world)? => {
            reveal_asset(world, HEALTH)?;
            probe.step = Step::HealthSource;
        }
        Step::HealthSource if expanded_model_ready(world, HEALTH) && !busy => {
            if crate::standalone::validation_fixture::open_scene_tree(world)? { probe.step = Step::HealthPick; }
        }
        // 先选动作，报告必须覆盖未被动作使用的材质。只通过原按钮和原目录行推进。
        Step::HealthPick if click_tree_item(world, fixture, ContentKind::Animation, 0)? => probe.step = Step::HealthCheck,
        Step::HealthCheck if click(world, fixture, "asset-health")? => probe.step = Step::HealthFirst,
        Step::HealthFirst if !busy => {
            if let Some(text) = caption(world).filter(|s| s.contains("materials[1]") && s.contains("VENDOR_health_first")) {
                fixture.created_clip_proof.as_mut().ok_or("缺少体检回执")?["health_first"] = json!(text);
                if click(world, fixture, "dependency-next")? { probe.step = Step::HealthSecond; }
            } else if fixture.click.is_some() && click(world, fixture, "dependency-next")? {
                probe.step = Step::HealthSecond;
            }
        }
        Step::HealthSecond => {
            if let Some(text) = caption(world).filter(|s| s.contains("materials[2]") && s.contains("VENDOR_health_second")) {
                fixture.created_clip_proof.as_mut().ok_or("缺少体检回执")?["health_second"] = json!(text);
                capture_mode(world, "glb-health.png")?;
                probe.step = Step::HealthReport;
            }
        }
        Step::HealthReport if mode_captured(world)? => probe.step = Step::HealthLocate,
        Step::HealthLocate if click(world, fixture, "dependency-locate")? => probe.step = Step::HealthVerify,
        Step::HealthVerify if !busy && caption(world).is_none() => {
            let Some(row) = tree_item(world, ContentKind::Material, 2) else { return Ok(false); };
            let highlighted = world.get::<BackgroundColor>(row)
                .is_some_and(|color| color.0 == feathrise_editor_ui::colors::SELECT_BG);
            let selection = world.resource::<GlbTreeSelection>();
            let Some(item) = selection.single_item().filter(|i| i.kind == ContentKind::Material && i.id == 2)
                else { return Ok(false); };
            let Some(properties) = selection.properties.as_ref().filter(|_| highlighted) else { return Ok(false); };
            let author = world.resource::<AnimationEditorState>();
            let session = author.current().ok_or("体检定位后文档丢失")?;
            if selection.path != author.active || author.active.as_ref() != Some(&paths.assets.join(HEALTH))
                || session.dirty() || session.cursor != 0 || !session.history.is_empty() {
                return Err("体检定位切错文档或产生了历史".into());
            }
            fixture.created_clip_proof.as_mut().ok_or("缺少体检回执")?["health_location"] = json!({
                "kind":item.kind.key(), "index":item.id, "name":properties.name, "highlighted":highlighted,
                "history":session.history.len(), "dirty":session.dirty(), "cursor":session.cursor,
            });
            capture_mode(world, "glb-health-located.png")?;
            probe.step = Step::HealthLocated;
        }
        Step::HealthLocated if mode_captured(world)? => return Ok(true),
        _ => {}
    }
    if before != probe.step {
        trace(
            fixture,
            json!({"kind":"glb_composition","step":format!("{before:?}"),"status":status}),
        );
    }
    Ok(false)
}

fn read_outputs(assets: &std::path::Path) -> Result<Value, String> {
    let read = |name: &str| {
        let bytes = std::fs::read(assets.join(name)).map_err(|e| e.to_string())?;
        gltf::Gltf::from_slice(&bytes).map_err(|e| e.to_string())
    };
    let target = read(TARGET)?;
    let exported = read("scene/actor_所选.glb")?;
    let names = |g: &gltf::Gltf| {
        g.animations()
            .map(|clip| clip.name().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    if names(&target) != ["FixtureMotion", "FixtureMotion_2"]
        || names(&exported) != ["FixtureMotion_2"]
        || target.skins().count() != 1
        || target.meshes().count() != 1
        || exported.meshes().count() != 0
        || exported
            .animations()
            .next()
            .is_none_or(|clip| clip.channels().count() == 0)
    {
        return Err("两份来源、所选另存或角色蒙皮的独立磁盘回读不符".into());
    }
    // 新目录只放目标自己的落盘字节，加载器无法复用已开的文档、标签或同目录动作。
    let reopened = assets.join(REOPENED);
    std::fs::create_dir(reopened.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::copy(assets.join(TARGET), &reopened).map_err(|e| e.to_string())?;
    Ok(
        json!({"saved_clips": names(&target), "exported_clips": names(&exported), "saved_skins": 1, "source_count": 2, "reopened":REOPENED}),
    )
}
