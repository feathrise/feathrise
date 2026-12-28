//! 原生窗口实拖同文件材质；校验正在显示的四个图元、原动画草稿、磁盘引用与新路径重开。

use super::*;
mod motion;
use feathrise_editor_animation_model::{
    resources::BindingState,
    types::{EmbeddedNodeIndex, EmbeddedPrimitive},
};

const FILE: &str = "scene/material-slots.glb";
const REOPENED: &str = "independent-material/material-slots.glb";
const OLD: [u8; 4] = [0, 0, 0, 0];
const NEW: [u8; 4] = [1, 0, 0, 0];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Open,
    OpenCreateMenu,
    CreateClip,
    FullTree(u8),
    Tree,
    Slots,
    Primitive,
    Materials,
    Drag,
    Preview,
    DraftImage,
    Undo,
    Redo,
    Save,
    Read,
    Reopen,
    Image,
    Motion(motion::Stage),
}

#[derive(Resource, Default)]
struct Probe {
    step: Step,
    button: Option<(Entity, bevy::math::DVec2)>,
    drag: Option<(Entity, bevy::math::DVec2, bevy::math::DVec2, u8)>,
    read: Option<Task<Result<Value, String>>>,
    proof: Value,
}

pub(super) fn enabled() -> bool {
    std::env::var("FEATHRISE_MATERIAL_SLOT_VALIDATION").as_deref() == Ok("1")
}

pub(super) fn start(world: &mut World) -> Result<(), String> {
    world.init_resource::<Probe>();
    reveal_asset(world, FILE)
}

pub(super) fn published(world: &World) -> bool {
    let author = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    // 新建后点回对象可能已回到静态模型。只有动画接管画布时才等待姿势容器。
    if author.editing_animation() || author.timeline_shown() && author.visible() {
        world.resource::<PreviewRuntime>().model_pose_published(author, preview, world.resource::<BindingState>())
    } else {
        author.current().is_some_and(|s| preview.displayed_model_document(&s.document).is_some())
    }
}

pub(super) fn diagnostic(world: &mut World) -> Value {
    let stage = world
        .get_resource::<Probe>()
        .map(|p| format!("{:?}", p.step));
    let file = world
        .resource::<AssetPreviewState>()
        .selected_path
        .clone()
        .unwrap_or_default();
    let colors = colors(world, &file);
    let displayed = published(world);
    let groups = crate::ui::scene_source_glb::object_sections_for_validation(world, false).is_some();
    let button = bridge::composition_button(world,"slot-redo").map(|e| {
        json!({"entity":format!("{e:?}"),"visible":crate::standalone::validation_fixture::ui_visible(world,e)})
    });
    let slots = bridge::composition_button(world, "slots")
        .map(|e| crate::standalone::validation_fixture::ui_visible(world, e));
    let fields = crate::ui::asset_preview::validation_item_fields(world);
    let tree = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
    let session = world.resource::<AnimationEditorState>().current();
    json!({"stage":stage,"visible_materials":colors,"redo_button":button,"slots_visible":slots,"published":displayed,"object_groups":groups,
        "tree_path":tree.path,"tree_item":tree.item.map(|item| format!("{:?}{}", item.kind, item.id)),"fields":fields,
        "source_changed":session.map(|s|s.source_changed),"disk_conflict":session.map(|s|s.external_change_confirmed),
        "dirty":session.map(|s|s.dirty()),"clips":session.map(|s|s.document.clips.len())})
}

pub(super) fn advance(
    world: &mut World,
    fixture: &mut Fixture,
    paths: &Paths,
) -> Result<bool, String> {
    world.resource_scope(|world, mut p: Mut<Probe>| step(world, &mut p, fixture, paths))
}

fn step(
    world: &mut World,
    probe: &mut Probe,
    fixture: &mut Fixture,
    paths: &Paths,
) -> Result<bool, String> {
    if let Step::Motion(stage) = probe.step { return motion::advance(world, probe, fixture, paths, stage); }
    let author = world.resource::<AnimationEditorState>();
    let file = if probe.step == Step::Reopen || probe.step == Step::Image {
        REOPENED
    } else {
        FILE
    };
    let active = author.active.as_ref() == Some(&paths.assets.join(file));
    let ready = active && !author.busy() && author.current().is_some_and(|s| !s.source_changed);
    // 旧预览根也可能已换成草稿颜色。等本次文档、完整姿势和对象属性同时发布，再点击原材质槽按钮。
    let await_panel = matches!(probe.step, Step::Slots | Step::Primitive | Step::Preview | Step::Undo | Step::Redo | Step::Save);
    let cursor = author.current().map(|s| s.cursor);
    let clean = author.current().is_some_and(|s| !s.dirty());
    let count = author.active_document().map(|d| d.clips.len());
    let status = author.status.clone();
    if await_panel && fixture.click.is_none() && (!ready || !published(world)
        || crate::ui::scene_source_glb::object_sections_for_validation(world, false).is_none())
    {
        probe.button = None;
        return Ok(false);
    }
    let mut click = |w: &mut World, f: &mut Fixture, name: &str| {
        let button = bridge::composition_button(w, name);
        if f.click.is_none() {
            // 几何摘要排版和滚动会移动槽位。原按钮在相邻布局中位置不变后再按下。
            let anchor = button.and_then(|e| Some((e, w.get::<UiGlobalTransform>(e)?.translation.as_dvec2())));
            if std::mem::replace(&mut probe.button, anchor) != anchor { return Ok(false); }
        }
        click_property_button(w, f, name, button)
    };
    let before = probe.step;
    match before {
        Step::Open
            if expanded_model_ready(world, FILE) && ready && colors(world, FILE) == Some(OLD) =>
        {
            probe.step = Step::OpenCreateMenu;
        }
        Step::OpenCreateMenu if click_create_animation_menu(world, fixture)? => probe.step = Step::CreateClip,
        Step::CreateClip
            if click_animation_button(world, fixture, bridge::AnimationCommand::CreateClip)? =>
        {
            probe.step = Step::FullTree(0);
        }
        Step::FullTree(frame) if ready && count == Some(2) && cursor == Some(1) => {
            if crate::standalone::validation_fixture::open_scene_tree(world)? {
                probe.step = crate::standalone::validation_fixture::scene_tree::set_compact(world, false, frame)?
                    .map_or(Step::Tree, Step::FullTree);
            }
        }
        Step::Tree if click_tree_item(world, fixture, ContentKind::Node, 0)? => probe.step = Step::Slots,
        Step::Slots if click(world, fixture, "slots")? => probe.step = Step::Primitive,
        Step::Primitive if click(world, fixture, "slot-first")? => probe.step = Step::Materials,
        Step::Materials if reveal_resource(world, fixture, ContentKind::Material, 1)? => probe.step = Step::Drag,
        Step::Drag => {
            let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
            if probe.drag.is_some() {
                if crate::ui::file_manager_validation::drag(world, &mut probe.drag, window, None, Default::default()) {
                    probe.step = Step::Preview;
                }
                return Ok(false);
            }
            let (Some(from), Some(to)) = (
                tree_item(world, ContentKind::Material, 1),
                bridge::composition_button(world, "slot-first"),
            ) else {
                return Ok(false);
            };
            if !crate::standalone::validation_fixture::ui_visible(world, to) {
                crate::standalone::validation_fixture::reveal_property_control(world, to)?;
                return Ok(false);
            }
            let point = world
                .get::<UiGlobalTransform>(to)
                .unwrap()
                .translation
                .as_dvec2();
            if let Some(origin) = crate::standalone::glb_tree_validation::caption_point(world, from) {
                probe.drag = Some((from, origin, point, 0));
            }
        }
        Step::Preview
            if ready
                && count == Some(2)
                && cursor == Some(2)
                && colors(world, FILE) == Some(NEW) =>
        {
            probe.proof = json!({"preview":NEW});
            capture_mode(world, "glb-material-draft.png")?;
            probe.step = Step::DraftImage;
        }
        Step::DraftImage if mode_captured(world)? => probe.step = Step::Undo,
        Step::Undo if click(world, fixture, "slot-undo")? => probe.step = Step::Redo,
        Step::Redo
            if fixture.click.is_some()
                || ready
                    && cursor == Some(1)
                    && count == Some(2)
                    && colors(world, FILE) == Some(OLD) =>
        {
            probe.proof["undo"] = json!(OLD);
            if click(world, fixture, "slot-redo")? {
                probe.step = Step::Save;
            }
        }
        Step::Save
            if fixture.click.is_some()
                || ready && cursor == Some(2) && !clean && colors(world, FILE) == Some(NEW) =>
        {
            probe.proof["redo"] = json!(NEW);
            if click(world, fixture, "slot-save")? {
                probe.step = Step::Read;
            }
        }
        Step::Read if probe.read.is_none() && ready && clean => {
            let root = paths.assets.clone();
            probe.read = Some(IoTaskPool::get().spawn(async move { read(&root) }));
        }
        Step::Read if probe.read.is_some() => {
            if let Some(done) = probe.read.as_mut().and_then(check_ready) {
                let saved = done?;
                probe.proof["saved_clips"] = saved["clips"].clone();
                probe.proof["meshes"] = saved["meshes"].clone();
                reveal_asset(world, REOPENED)?;
                probe.step = Step::Reopen;
            }
        }
        Step::Reopen
            if expanded_model_ready(world, REOPENED)
                && ready
                && clean
                && cursor == Some(0)
                && count == Some(2)
                && colors(world, REOPENED) == Some(NEW) =>
        {
            probe.proof["reopened"] = json!(NEW);
            fixture.created_clip_proof.as_mut().ok_or("缺少动画回执")?["material_slots"] =
                probe.proof.clone();
            capture_mode(world, "glb-material-slots.png")?;
            probe.step = Step::Image;
        }
        Step::Image if mode_captured(world)? => {
            probe.read = None;
            probe.step = Step::Motion(motion::Stage::Tree(false));
        }
        _ => {}
    }
    if before != probe.step {
        trace(
            fixture,
            json!({"kind":"material_slots","step":format!("{before:?}"),"status":status}),
        );
    }
    Ok(false)
}

/// 同文件与跨文件用同一分组箭头进入，英文本地化下也定位真实行。
pub(super) fn reveal_resource(world: &mut World, fixture: &mut Fixture, kind: ContentKind, index: usize) -> Result<bool, String> {
    if tree_item(world, kind, index).is_some() && fixture.click.is_none() { return Ok(true); }
    // 材质和纹理分组默认折叠，点分组自身的箭头，保留右侧原部件的材质槽。
    use crate::ui::gltf_browser::SceneEditorGltfBrowserRowText;
    let group = world.query_filtered::<(Entity, &Text), With<SceneEditorGltfBrowserRowText>>()
        .iter(world).find_map(|(entity, label)| {
            if label.as_str() != kind.label() && !label.as_str().eq_ignore_ascii_case(kind.key()) { return None; }
            let caption = world.get::<ChildOf>(entity)?.parent();
            let row = world.get::<ChildOf>(caption)?.parent();
            crate::standalone::scene_format_validation::tree_branch_arrow(world, row)
        });
    let action = if kind == ContentKind::Texture { "ExpandTextures" } else { "ExpandMaterials" };
    click_window_button(world, fixture, action, |_| group)?;
    Ok(false)
}

/// 返回两个实例、各两个图元的真实可见网格和材质句柄，独立于文档元数据。
pub(super) fn visible_primitives(world: &mut World, path: &str) -> Option<[(Entity, Handle<Mesh>, Handle<StandardMaterial>); 4]> {
    let preview = world.resource::<AssetPreviewState>();
    let [a, b] = world
        .get_resource::<BindingState>()
        .map_or([None; 2], |r| r.weight_roots(path));
    let roots = [preview.scene_root(), a, b];
    let mut result = [const { None }; 4];
    let mut query = world.query::<(
        Entity,
        &ChildOf,
        &EmbeddedPrimitive,
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &InheritedVisibility,
    )>();
    for (entity, parent, primitive, mesh, handle, visibility) in query.iter(world) {
        if !visibility.get() {
            continue;
        }
        let p = parent.parent();
        let Some(node) = world.get::<EmbeddedNodeIndex>(p) else {
            continue;
        };
        if node.0 > 1 || primitive.index > 1 {
            continue;
        }
        let mut e = Some(p);
        while let Some(entity) = e {
            if roots.contains(&Some(entity)) {
                break;
            }
            e = world.get::<ChildOf>(entity).map(ChildOf::parent);
        }
        if e.is_none() {
            continue;
        }
        result[2 * node.0 + primitive.index] = Some((entity, mesh.0.clone(), handle.0.clone()));
    }
    let [a, b, c, d] = result;
    Some([a?, b?, c?, d?])
}

fn colors(world: &mut World, path: &str) -> Option<[u8; 4]> {
    let mut result = [u8::MAX; 4];
    for (index, (_, _, handle)) in visible_primitives(world, path)?.iter().enumerate() {
        let material = world.resource::<Assets<StandardMaterial>>().get(handle)?;
        let color = material.base_color.to_linear().to_f32_array();
        result[index] = if near_color(color, [0.8, 0.05, 0.04, 1.0]) {
            0
        } else if near_color(color, [0.03, 0.2, 0.85, 1.0]) {
            1
        } else if near_color(material.base_color.to_srgba().to_f32_array(), [0.125, 0.75, 0.25, 1.0])
            && (material.perceptual_roughness - 0.375).abs() < 1e-5 {
            2
        } else {
            return None;
        };
    }
    (!result.contains(&u8::MAX)).then_some(result)
}

fn read(root: &std::path::Path) -> Result<Value, String> {
    let bytes = std::fs::read(root.join(FILE)).map_err(|e| e.to_string())?;
    let file = gltf::Gltf::from_slice(&bytes).map_err(|e| e.to_string())?;
    let slots = file
        .nodes()
        .map(|n| {
            n.mesh().map(|m| {
                m.primitives()
                    .filter_map(|p| p.material().index())
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    if slots != [Some(vec![1, 0]), Some(vec![0, 0])]
        || file.meshes().count() != 2
        || file.animations().count() != 2
    {
        return Err("目标文件的共享材质引用或先前未保存动画不符".into());
    }
    let dest = root.join(REOPENED);
    std::fs::create_dir(dest.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::copy(root.join(FILE), dest).map_err(|e| e.to_string())?;
    Ok(json!({"clips":file.animations().count(),"meshes":file.meshes().count()}))
}
