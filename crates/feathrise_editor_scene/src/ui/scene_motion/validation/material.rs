//! 用真实属性框和共享时间轴编辑材质，同时核对静态摆放、实际渲染材质和落盘曲线。

use super::*;
use bevy::input::{mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
use feathrise_scene_content::{SceneMotionMaterialSample, SceneMotionMaterialTrack};

const R: PlacementTransformField = PlacementTransformField::CuboidColorR;
const ROUGHNESS: PlacementTransformField = PlacementTransformField::CuboidRoughness;
const BASE: [f32; 4] = [100.0, 146.0, 187.0, 0.7];
const END: [f32; 4] = [240.0, 146.0, 187.0, 0.2];

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Step {
    #[default]
    SeekFirst,
    ColorTrack,
    RoughnessTrack,
    InsertFirst,
    SeekEnd,
    Red,
    TypeRed,
    Roughness,
    TypeRoughness,
    InsertEnd,
    SeekMiddle,
    Interpolated,
    End,
}

pub(super) fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    use self::Step::*;
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
    match run.material {
        SeekFirst => {
            if commit(world, SceneMotionField::Frame, 0.0) { run.material = ColorTrack; }
        }
        ColorTrack => {
            if !at_frame(world, 0.0) { return Ok(false); }
            let row = timeline::reveal_row(world, PLATFORM, Some(Channel::MaterialColor))?.map(|(entity, _)| entity);
            if click(world, run, row)? { run.material = RoughnessTrack; }
        }
        RoughnessTrack => {
            if !world.resource::<Workbench>().keys_channel(Channel::MaterialColor) { return Ok(false); }
            // 先滚动到粗糙度，再按住 Ctrl 加选，避免 Ctrl 与滚轮同时触发时间缩放。
            let Some((row, _)) = timeline::reveal_row(world, PLATFORM, Some(Channel::MaterialRoughness))?
            else { return Ok(false); };
            if !world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft) {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                return Ok(false);
            }
            if click(world, run, Some(row))? { run.material = InsertFirst; }
        }
        InsertFirst => {
            if !world.resource::<Workbench>().keys_channel(Channel::MaterialRoughness) { return Ok(false); }
            if world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft) {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                return Ok(false);
            }
            if click_button(world, run, SceneMotionButton::InsertKey)? { run.material = SeekEnd; }
        }
        SeekEnd => {
            if track(world).is_some_and(|track| track.color.len() == 1 && track.roughness.len() == 1)
                && commit(world, SceneMotionField::Frame, PEAK_FRAME) { run.material = Red; }
        }
        Red | Roughness => {
            let red = matches!(run.material, Red);
            if !at_frame(world, PEAK_FRAME) || !red && !property_display(world, R, END[0]) { return Ok(false); }
            let control = reveal_property(world, window, if red { R } else { ROUGHNESS })?;
            if click(world, run, control)? { run.material = if red { TypeRed } else { TypeRoughness }; }
        }
        TypeRed | TypeRoughness => {
            let red = matches!(run.material, TypeRed);
            let control = property_field(world, if red { R } else { ROUGHNESS }).map(|(entity, _)| entity);
            if crate::standalone::validation_fixture::type_numeric(world, control, if red { "240" } else { "0.2" })? {
                run.material = if red { Roughness } else { InsertEnd };
            }
        }
        InsertEnd => {
            if !render_matches(world, END) || !property_display(world, ROUGHNESS, END[3]) { return Ok(false); }
            if click_button(world, run, SceneMotionButton::InsertKey)? { run.material = SeekMiddle; }
        }
        SeekMiddle => {
            if track(world).is_some_and(|track| saved_keys(track).is_ok())
                && commit(world, SceneMotionField::Frame, 30.0) { run.material = Interpolated; }
        }
        Interpolated => {
            let ratio = 1.0 / 3.5;
            let value = std::array::from_fn(|i| BASE[i] + (END[i] - BASE[i]) * ratio);
            if at_frame(world, 30.0) && render_matches(world, value) && property_display(world, R, value[0])
                && commit(world, SceneMotionField::Frame, PEAK_FRAME) { run.material = End; }
        }
        End => return Ok(at_frame(world, PEAK_FRAME) && render_matches(world, END)),
    }
    Ok(false)
}

fn reveal_property(world: &mut World, window: Entity, field: PlacementTransformField) -> Result<Option<Entity>, String> {
    let Some((entity, _)) = property_field(world, field) else { return Ok(None); };
    let mut parents = world.query::<&ChildOf>();
    let Some(scroll) = parents.query(world).iter_ancestors(entity)
        .find(|&parent| world.get::<crate::components::SceneEditorRightPanelScroll>(parent).is_some())
    else { return Err("动画材质输入未挂在原属性滚动区".into()); };
    let y = world.get::<UiGlobalTransform>(entity).ok_or("动画材质输入缺少布局")?.translation.y;
    let center = world.get::<UiGlobalTransform>(scroll).ok_or("属性滚动区缺少布局")?.translation;
    let half = world.get::<ComputedNode>(scroll).ok_or("属性滚动区缺少尺寸")?.size().y * 0.5;
    if (y - center.y).abs() < half - 12.0 { return Ok(Some(entity)); }
    move_cursor(world, window, center.as_dvec2());
    if world.get::<RelativeCursorPosition>(scroll).is_some_and(RelativeCursorPosition::cursor_over) {
        crate::standalone::validation_fixture::window_event(world, MouseWheel {
            window, unit: MouseScrollUnit::Line, x: 0.0, y: if y < center.y { 1.0 } else { -1.0 }, phase: TouchPhase::Moved,
        });
    }
    Ok(None)
}

fn track(world: &World) -> Option<&SceneMotionMaterialTrack> {
    Some(&world.resource::<EditorAuthoringSession>().draft.as_ref()?.motion.get(PLATFORM)?.material)
}

fn render_matches(world: &World, expected: [f32; 4]) -> bool {
    let Some(root) = world.resource::<Workbench>().pose.as_ref().map(|pose| pose.entity) else { return false; };
    let root = world.get::<crate::ui::mesh_projection::instance_scan::PublishedMeshGroup>(root)
        .map_or(root, |group| group.0);
    let Some(mesh_material) = world.get::<MeshMaterial3d<StandardMaterial>>(root).or_else(||
        world.get::<Children>(root)?.iter().find_map(|child| world.get::<MeshMaterial3d<StandardMaterial>>(child)))
        else { return false; };
    let Some(material) = world.resource::<Assets<StandardMaterial>>().get(&mesh_material.0) else { return false; };
    let color = material.base_color.to_srgba();
    [(color.red * 255.0, expected[0]), (color.green * 255.0, expected[1]), (color.blue * 255.0, expected[2])]
        .into_iter().all(|(actual, expected)| (actual - expected).abs() < 0.1)
        && (material.perceptual_roughness - expected[3]).abs() < 0.001
}

pub(super) fn restored(world: &World) -> bool {
    at_frame(world, PEAK_FRAME) && render_matches(world, END)
}

/// 仅在独占的普通网格重开窗口切换语言和尺寸，核对正式材质输入及预览没有丢失。
pub(super) fn layout(world: &mut World, run: &mut Run, index: usize) -> Result<bool, String> {
    use feathrise_editor_core::{EditorLocalePreference, EditorSettings};
    use feathrise_editor_ui::localization::EditorLocale;
    let cases = [
        (EditorLocale::Chinese, 1600., 930., "material-zh-wide.png"),
        (EditorLocale::English, 1600., 930., "material-en-wide.png"),
        (EditorLocale::English, 1240., 800., "material-en-narrow.png"),
        (EditorLocale::Chinese, 1240., 800., "material-zh-narrow.png"),
    ];
    let Some(&(locale, width, height, name)) = cases.get(index) else {
        run.report["material_layouts"] = json!(cases.map(|(_, _, _, name)| name));
        return Ok(true);
    };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    let mut primary = world.get_mut::<Window>(window).unwrap();
    if (primary.width() - width).abs() > 1. || (primary.height() - height).abs() > 1. {
        primary.set_maximized(false);
        primary.resolution.set(width, height);
        return Ok(false);
    }
    if *world.resource::<EditorLocale>() != locale {
        world.resource_mut::<EditorSettings>().ui_locale = match locale {
            EditorLocale::Chinese => EditorLocalePreference::Chinese,
            EditorLocale::English => EditorLocalePreference::English,
        };
        return Ok(false);
    }
    if restored(world) && let Some(root) = reveal_property(world, window, ROUGHNESS)?
        && world.get::<Children>(root).is_some_and(|children| children.iter().any(|id|
            world.get::<Text>(id).is_some_and(|text| text.as_str() == locale.text("label.roughness"))))
        && property_display(world, R, END[0]) && property_display(world, ROUGHNESS, END[3]) {
        request_screenshot(world, run.directory.join(name));
        run.step = super::Step::Finish(index + 1);
    }
    Ok(false)
}

pub(super) fn saved_keys(track: &SceneMotionMaterialTrack) -> Result<Value, String> {
    for (keys, expected) in [
        (&track.color, [BASE, END].map(|[r, g, b, _]| [r, g, b].map(|value| value / 255.0))),
        (&track.roughness, [[BASE[3], 0.0, 0.0], [END[3], 0.0, 0.0]]),
    ] {
        if keys.len() != 2 { return Err("每条材质通道应包含两个关键帧".into()); }
        for ((key, time), expected) in keys.iter().zip([0.0, 3.5]).zip(expected) {
            if key.time != time || key.value.into_iter().zip(expected).any(|(actual, expected)| (actual - expected).abs() > 0.00001) {
                return Err("材质关键帧的时间或值和属性栏不一致".into());
            }
        }
    }
    Ok(json!({"color_keys":track.color,"roughness_keys":track.roughness}))
}

pub(super) fn verify_static(world: &World, asset: &feathrise_scene_content::ScenePlacementAssetTarget) -> Result<(), String> {
    if !asset.is_builtin_mesh() {
        // 普通网格以源图元 PBR 为准。父进程另行回读主文件并逐字段核对标准材质。
        let base = world.resource::<Workbench>().sampled.as_ref().ok_or("缺少普通网格采样")?.base_material;
        let color = base.color.ok_or("普通网格未解析标准基础色")?;
        if color.iter().zip(BASE).any(|(v, c)| (v * 255.0 - c).abs() > 0.1)
            || base.roughness != Some(BASE[3]) { return Err(format!("普通网格的静态 PBR 与验收夹具不一致 {base:?}")); }
        return Ok(());
    }
    let expected = SceneMotionMaterialSample {
        color: Some([BASE[0], BASE[1], BASE[2]].map(|value| value / 255.0)),
        roughness: Some(BASE[3]),
    };
    if SceneMotionMaterialSample::base(asset) != expected { return Err("材质动画不能覆盖夹具的静态属性".into()); }
    Ok(())
}
