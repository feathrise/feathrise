//! 模型预设窗口按实际渲染的几何、材质和公共面板核对切档、独显及保存。
use super::*;
use crate::ui::vegetation_preset_editor::{PresetLodThumbnail, types::MeshLodField};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use feathrise_scene::author_view::ShadingView;
use feathrise_scene_content::VegetationPresetRuntime;

#[derive(Resource, Default)]
struct CollisionReadback(Option<usize>);

/// 直接从公共相机的颜色目标取样，等待碰撞线真正绘出再保存窗口截图。
fn collision_pixels(world: &mut World) -> Option<usize> {
    if let Some(previous) = world.get_resource::<CollisionReadback>() {
        let count = previous.0?;
        if count >= 3 {
            return Some(count);
        }
    }
    let target = world.resource::<AssetPreviewState>().validation_render_target()?;
    world.insert_resource(CollisionReadback::default());
    world.spawn(Screenshot::image(target)).observe(
        |shot: On<ScreenshotCaptured>, mut read: ResMut<CollisionReadback>| {
            let size = shot.image.size();
            let mut hits = 0;
            for y in 0..64 {
                for x in 0..96 {
                    let Ok(color) = shot
                        .image
                        .get_color_at((2 * x + 1) * size.x / 192, (2 * y + 1) * size.y / 128)
                    else {
                        continue;
                    };
                    let [r, g, b, _] = color.to_srgba().to_u8_array();
                    if r >= 145 && g >= 70 && r.saturating_sub(g) >= 40 && g.saturating_sub(b) >= 35 {
                        hits += 1;
                    }
                }
            }
            read.0 = Some(hits);
        },
    );
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Near,
    NearImage,
    Far,
    FarReady,
    First,
    Part,
    Solo,
    Wire,
    WireImage,
    Collision,
    Material,
    CollisionImage,
    Basics,
    BasicReady,
    Distance,
    Edit,
    Edited,
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<bool, String> {
    use self::Step::*;
    let field = PresetField::MeshLod {
        lod: 0,
        field: MeshLodField::EndBegin,
    };
    let action = match step {
        Far => Some((Action::SelectLod(3), FarReady)),
        First => Some((Action::SelectLod(0), Part)),
        Part => Some((Action::SelectPart(1), Solo)),
        Solo => Some((Action::ToggleMeshSolo, Wire)),
        Wire => Some((Action::MeshWire(true), WireImage)),
        Collision => Some((Action::SelectSection(PresetEditorSection::MeshCollision), Material)),
        Material => Some((Action::MeshWire(false), CollisionImage)),
        Basics => Some((Action::SelectSection(PresetEditorSection::Basics), BasicReady)),
        Distance => Some((Action::SelectSection(PresetEditorSection::MeshLod), Edit)),
        _ => None,
    };
    if let Some((action, next)) = action {
        if press(world, run, window, action) {
            run.step = super::Step::Mesh(next);
        }
        return Ok(false);
    }
    match step {
        Near => {
            if !ready(world, run, 0, None)? {
                return Ok(false);
            }
            let draft = world.resource::<VegetationPresetEditorState>().active_draft().unwrap();
            if let VegetationPresetRuntime::Mesh { lods, .. } = &draft.descriptor.runtime
                && lods[0].end[0] != if run.reopen { 74.0 } else { 75.0 }
            {
                return Err("首档距离或重开数据错误".into());
            }
            let images: std::collections::HashSet<_> = world
                .query::<(&PresetLodThumbnail, &ImageNode)>()
                .iter(world)
                .filter(|(_, image)| image.color == Color::WHITE)
                .map(|(_, image)| image.image.id())
                .collect();
            if images.len() != 4 {
                run.evidence.insert(
                    "thumbnail_progress".into(),
                    json!(crate::ui::asset_thumbnails::validation_lod_progress(world)?),
                );
                return Ok(false);
            }
            run.evidence.remove("thumbnail_progress");
            run.evidence.insert("lod_thumbnails".into(), json!(images.len()));
            request_screenshot(world, run.output.join("mesh-lod.png"));
            run.step = super::Step::Mesh(NearImage);
        }
        NearImage => {
            if let Some(result) = screenshot_result(world) {
                result?;
                if run.reopen {
                    return Ok(true);
                }
                run.step = super::Step::Mesh(Far);
            }
        }
        FarReady => {
            if ready(world, run, 3, None)? {
                run.step = super::Step::Mesh(First);
            }
        }
        WireImage | CollisionImage => {
            let solo = step == WireImage;
            let name = if solo {
                "mesh-part-wire.png"
            } else {
                "mesh-collision.png"
            };
            if run.evidence.contains_key(name) {
                if let Some(result) = screenshot_result(world) {
                    result?;
                    run.step = super::Step::Mesh(if solo { Collision } else { Basics });
                }
            } else if ready(world, run, 0, solo.then_some(1))? {
                let state = world.resource::<AssetPreviewState>();
                let view = state
                    .validation_camera()
                    .and_then(|camera| world.get::<ShadingView>(camera));
                if solo != view.is_some_and(|v| v.wire.z > 0.5) {
                    return Ok(false);
                }
                if !solo
                    && !world
                        .resource::<VegetationPresetEditorState>()
                        .mesh_preview()
                        .and_then(|s| s.collision)
                        .is_some_and(|c| !matches!(c, feathrise_scene_content::VegetationPresetCollision::None))
                {
                    return Err("碰撞分区没有形状".into());
                }
                if !solo {
                    let lines = crate::ui::asset_preview::gltf_tree::selection_line_count(world).unwrap_or(0);
                    if lines == 0 {
                        return Ok(false);
                    }
                    let Some(pixels) = collision_pixels(world) else {
                        return Ok(false);
                    };
                    run.evidence
                        .insert("collision_outline_color_samples".into(), json!(pixels));
                    run.evidence.insert("collision_outline_segments".into(), json!(lines));
                }
                request_screenshot(world, run.output.join(name));
                run.evidence.insert(name.into(), json!(true));
            }
        }
        BasicReady => {
            if ready(world, run, 0, None)? {
                run.step = super::Step::Mesh(Distance);
            }
        }
        Edit => {
            if run.click.is_some() || world.resource::<VegetationPresetEditorState>().active_field != Some(field) {
                press(world, run, window, Action::Focus(field));
                return Ok(false);
            }
            // 正式数值框把 75 改为 74。只有随后用户路径的保存回执和跨进程回读可以结案。
            for (code, key, text) in [
                (KeyCode::Backspace, Key::Backspace, None),
                (KeyCode::Digit4, Key::Character("4".into()), Some("4".into())),
                (KeyCode::Enter, Key::Enter, None),
            ] {
                window_event(
                    world,
                    KeyboardInput {
                        window,
                        key_code: code,
                        logical_key: key.clone(),
                        state: ButtonState::Pressed,
                        repeat: false,
                        text,
                    },
                );
                key_state(world, window, code, key, ButtonState::Released);
            }
            run.step = super::Step::Mesh(Edited);
        }
        Edited => {
            let Some(draft) = world.resource::<VegetationPresetEditorState>().active_draft() else {
                return Ok(false);
            };
            if draft.dirty()
                && matches!(&draft.descriptor.runtime, VegetationPresetRuntime::Mesh { lods, .. } if lods[0].end[0] == 74.)
            {
                run.step = super::Step::Save;
            }
        }
        _ => {}
    }
    Ok(false)
}

fn ready(world: &mut World, run: &mut Run, lod: usize, part: Option<usize>) -> Result<bool, String> {
    let state = world.resource::<AssetPreviewState>();
    let Some(key) = state.embedded_model.filter(|k| k.lod == lod && k.part == part) else {
        return Ok(false);
    };
    if matches!(
        state.content,
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Failed,
            ..
        }
    ) {
        return Err(state.status.clone());
    }
    if !state.render_visible
        || !matches!(
            state.content,
            AssetPreviewContent::Model {
                phase: AssetPreviewPhase::Ready,
                ..
            }
        )
    {
        return Ok(false);
    }
    let root = state.current_model_root().ok_or("组合缺少根节点")?;
    let source = world
        .resource::<VegetationPresetEditorState>()
        .mesh_preview()
        .ok_or("没有模型草稿")?;
    let children = world.get::<Children>(root).ok_or("组合没有部件")?;
    if key != source.key || children.len() != source.parts.len() {
        return Err("发布了不完整或错档的部件".into());
    }
    let instance = world.get::<Transform>(root).ok_or("组合根缺少实例变换")?;
    if instance.translation != -Vec3::Y * source.embed || instance.scale != Vec3::splat(source.scale) {
        return Err("组合根的实例缩放或下扎深度不匹配".into());
    }
    let server = world.resource::<AssetServer>();
    let materials = world.resource::<Assets<StandardMaterial>>();
    for (child, p) in children.iter().zip(source.parts) {
        let mesh = world
            .get::<Mesh3d>(child)
            .and_then(|m| m.0.path())
            .map(ToString::to_string);
        let transform = world.get::<Transform>(child).ok_or("部件缺少变换")?;
        let material = world
            .get::<MeshMaterial3d<StandardMaterial>>(child)
            .ok_or("部件缺少材质句柄")?;
        let source_material = server
            .get_handle::<StandardMaterial>(p.material_path.clone())
            .or_else(|| server.get_handle::<StandardMaterial>(format!("{}/std", p.material_path)))
            .ok_or("指定的源材质未发布")?;
        let actual = materials.get(&material.0).ok_or("部件材质未发布")?;
        let original = materials.get(&source_material).ok_or("源材质未发布")?;
        let alpha = match p.material_overrides.alpha_mode {
            Some(feathrise_scene_content::MeshPresetAlphaMode::Opaque) => AlphaMode::Opaque,
            Some(feathrise_scene_content::MeshPresetAlphaMode::Mask { cutoff }) => AlphaMode::Mask(cutoff),
            Some(feathrise_scene_content::MeshPresetAlphaMode::Blend) => AlphaMode::Blend,
            None => original.alpha_mode,
        };
        if mesh.as_deref() != Some(&p.mesh_path)
            || transform.translation != Vec3::from(p.transform.translation)
            || transform.scale != Vec3::from(p.transform.scale)
            || !transform
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(p.transform.yaw_degrees.to_radians()), 0.00001)
            || actual.base_color != original.base_color
            || actual.base_color_texture != original.base_color_texture
            || actual.alpha_mode != alpha
            || actual.double_sided != p.material_overrides.double_sided.unwrap_or(original.double_sided)
            || (p.material_overrides.alpha_mode.is_none()
                && p.material_overrides.double_sided.is_none()
                && material.0 != source_material)
        {
            return Err(format!("部件 {} 的实际网格、变换或材质不匹配", p.part_id));
        }
    }
    run.evidence.insert(format!("lod_{lod}_geometry"), json!(state.status));
    let refs: Vec<_> = source
        .parts
        .iter()
        .map(|p| json!({"mesh":p.mesh_path, "material":p.material_path}))
        .collect();
    run.evidence.insert(
        format!("lod_{lod}_{}", part.map_or("all".into(), |p| p.to_string())),
        json!(refs),
    );
    let Some(panel) = mounted_panel(world) else {
        return Ok(false);
    };
    if run.panel.is_some_and(|prior| prior != panel) {
        return Err("切换分区时替换了公共视口".into());
    }
    run.panel = Some(panel);
    Ok(true)
}
