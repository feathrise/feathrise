//! 显式有限验收：通过普通地表动作、官方文本与实际后台保存留下可重开复核的证据。

// 普通宿主测试复用保存判定和真实未保存草稿。窗口动作与验收资源只由显式验收安装。
#[cfg(feature = "validation")]
#[path = "native_authoring_validation_domains.rs"]
mod domains;
#[cfg(feature = "validation")]
mod layout;
#[cfg(feature = "validation")]
mod resources;
mod types;

#[cfg(test)]
pub(crate) use tests::dirty_surface_fixture;
use types::{Domain, PresetProof};

#[cfg(feature = "validation")]
pub(crate) use resources::NativeAuthoringValidation;
#[cfg(feature = "validation")]
use types::{AuthoringReport, Phase, Pulse};
#[cfg(feature = "validation")]
use bevy::prelude::*;
#[cfg(feature = "validation")]
use feathrise_editor_ui::UiInteraction;
#[cfg(feature = "validation")]
use feathrise_editor_scene::game_authoring::scene_api::validation as scene_validation;
#[cfg(feature = "validation")]
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[cfg(feature = "validation")]
pub(crate) fn install(app: &mut App, project_root: PathBuf, asset_root: PathBuf) {
    let (surface_layer_startup, surface_tree_startup, surface_tree_toggles, surface_tree_reopen, surface_tree_preset) = {
        let mode = std::env::var("FEATHRISE_SURFACE_LAYER_STARTUP_VALIDATION");
        (matches!(mode.as_deref(), Ok("1" | "tree" | "tree-buttons" | "tree-buttons-reopen" | "tree-preset")),
            matches!(mode.as_deref(), Ok("tree" | "tree-buttons" | "tree-buttons-reopen" | "tree-preset")),
            mode.as_deref() == Ok("tree-buttons"), mode.as_deref() == Ok("tree-buttons-reopen"),
            mode.as_deref() == Ok("tree-preset"))
    };
    let measure_surface_open = surface_tree_preset
        && std::env::var("FEATHRISE_SURFACE_PRESET_OPEN_TIMING").as_deref() == Ok("1");
    let edit = !measure_surface_open
        && (surface_tree_preset || std::env::var("NEW_EDITOR_NATIVE_SMOKE_AUTHORING").as_deref() == Ok("1"));
    let (layout_capture, layout_error) = if surface_layer_startup {
        (None, layout::owned_output_directory(&project_root).err())
    } else if edit && std::env::var(layout::ENABLED).as_deref() == Ok("1") {
        match layout::LayoutCapture::from_env(&project_root) {
            Ok(capture) => (Some(capture), None),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let surface_paint = surface_tree_preset && !measure_surface_open && layout_error.is_none()
        && std::env::var("FEATHRISE_SURFACE_PRESET_PAINT_VALIDATION").as_deref() == Ok("1");
    if surface_paint {
        scene_validation::install_surface_comparison(app);
    }
    let phase = if layout_error.is_some() { Phase::Failed } else { Phase::Waiting };
    let marker = project_root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    app.insert_resource(NativeAuthoringValidation {
        report: AuthoringReport {
            schema: 2,
            scope: if measure_surface_open {
                "surface_preset_first_textured_preview"
            } else if surface_tree_preset {
                "surface_author_layer_scene_tree_preset_entry"
            } else if surface_tree_reopen {
                "surface_author_layer_scene_tree_controls_reopened"
            } else if surface_tree_toggles {
                "surface_author_layer_scene_tree_controls"
            } else if surface_tree_startup {
                "surface_author_layer_scene_tree_without_viewport_selection"
            } else if surface_layer_startup {
                "surface_author_layer_first_open_without_viewport_selection"
            } else {
                "ordinary_surface_text_edit_save_close_reopen"
            },
            mode: if measure_surface_open {
                "ordinary_surface_tree_preset_open_timing"
            } else if surface_tree_preset {
                "ordinary_surface_tree_preset_edit_save"
            } else if surface_tree_startup {
                "ordinary_surface_tree_startup_observation"
            } else if surface_layer_startup {
                "ordinary_surface_startup_observation"
            } else if edit {
                "ordinary_surface_edit_save_close"
            } else {
                "ordinary_surface_catalog_reopen_observation"
            },
            project_root,
            asset_root,
            complete: false,
            error: layout_error,
            brush_radius_before: None,
            brush_radius_after: None,
            surface_layer_startup: None,
            layout_captures: Vec::new(),
            preview_repeats_during_enlarge: None,
            presets: Vec::new(),
        },
        edit,
        marker,
        phase,
        index: 0,
        tab: None,
        pulse: None,
        tile_gesture: None,
        layout_capture,
        surface_tree_startup: surface_tree_startup.then(|| if surface_tree_preset {
            scene_validation::SurfaceTreeStartup::with_preset(measure_surface_open)
        } else if surface_tree_reopen {
            scene_validation::SurfaceTreeStartup::reopen()
        } else if surface_tree_toggles {
            scene_validation::SurfaceTreeStartup::with_toggles()
        } else {
            scene_validation::SurfaceTreeStartup::default()
        }),
        surface_paint,
        measure_surface_save: surface_tree_preset && !measure_surface_open
            && std::env::var("FEATHRISE_SURFACE_PRESET_SAVE_TIMING").as_deref() == Ok("1"),
        surface_save_timing: None,
        started: Instant::now(),
        phase_frames: 0,
    });
    if edit {
        app.add_systems(
            First,
            drive_tile_gesture
                .after(bevy::ecs::message::MessageUpdateSystems)
                .before(bevy::picking::PickingSystems::Input),
        );
    }
}

#[cfg(feature = "validation")]
impl NativeAuthoringValidation {
    pub(crate) fn report(&self) -> &AuthoringReport {
        &self.report
    }
    pub(crate) fn checks_surface_layer_startup(&self) -> bool {
        matches!(self.report.mode, "ordinary_surface_startup_observation" | "ordinary_surface_tree_startup_observation"
            | "ordinary_surface_tree_preset_edit_save" | "ordinary_surface_tree_preset_open_timing")
    }
    fn advance(&mut self, phase: Phase) {
        self.phase = phase;
        self.phase_frames = 0;
    }
    fn fail(&mut self, reason: impl Into<String>) {
        self.report.error = Some(reason.into());
        self.advance(Phase::Failed);
    }
}

#[cfg(feature = "validation")]
fn drive_tile_gesture(world: &mut World) {
    world.resource_scope(|world, mut fixture: Mut<NativeAuthoringValidation>| {
        let fixture = &mut *fixture;
        let Some(gesture) = fixture.tile_gesture.as_mut() else {
            return;
        };
        if fixture.phase == Phase::WaitEnlarge && gesture.release_pending()
            && let Some(tree) = fixture.surface_tree_startup.as_ref()
        {
            let tab = fixture.tab.expect("树行验收已打开预设");
            let before = fixture.report.presets[fixture.index].tile_meters_before;
            let expected = before * 2.0;
            // 正式样面层表必须先采用候选值。拖动期间草稿仍保留松手前的值。
            let Some(rendered) = tree.live_preset_tile_meters(world, tab) else { return; };
            if (rendered - expected).abs() >= 0.001 { return; }
            let id = &fixture.report.presets[fixture.index].stable_id;
            let draft = domains::tab(world, Domain::Surface, id).map(|fact| fact.tile_meters);
            if draft != Some(before) || !world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left) {
                fixture.fail("地表样面平铺拖动取证时已释放鼠标或提交草稿");
                return;
            }
            fixture.report.surface_layer_startup.as_mut().expect("树行预设已取证")
                ["preset_controls"]["live_drag"] = serde_json::json!({
                    "draft_tile_meters": before, "rendered_tile_meters": rendered, "button_held": true,
                });
        }
        if fixture.phase == Phase::WaitEnlarge && fixture.layout_capture.is_some() && gesture.release_pending() {
            // 在左键松开、草稿提交之前读取已绘预览，证明使用的是正在拖动的候选米数。
            let expected = 8.0 / (fixture.report.presets[fixture.index].tile_meters_before * 2.0);
            let displayed = layout::active_preview_repeats(world);
            fixture.report.preview_repeats_during_enlarge = displayed;
            if !displayed.is_some_and(|value| (value - expected).abs() < 0.006) {
                fixture.fail(format!("拖动期间地表预览仍未更新，预期每边 {expected:.2} 次，实际 {displayed:?}"));
                return;
            }
        }
        // 与原数字验收一致，每帧只投递一个边沿，读到真实捕获与拖动回显后才继续。
        match gesture.advance(world) {
            Ok(true) => fixture.tile_gesture = None,
            Ok(false) => {}
            Err(error) => {
                fixture.tile_gesture = None;
                let phase = fixture.phase;
                fixture.fail(format!("阶段{phase:?}：{error}"));
            }
        }
    });
}

#[cfg(feature = "validation")]
fn pulse_existing_button(world: &mut World, fixture: &mut NativeAuthoringValidation, entity: Entity) {
    world.entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    fixture.pulse = Some(Pulse { entity, synthetic: false });
}

#[cfg(feature = "validation")]
/// 与原场景夹具串行：保存交接后才编辑普通地表，全部IO仍使用生产后台事务。
pub(crate) fn drive(world: &mut World, start: bool) {
    const EXACT_METERS: f32 = 6.25;
    world.resource_scope(|world, mut fixture: Mut<NativeAuthoringValidation>| {
        let tree_preset = fixture.report.mode == "ordinary_surface_tree_preset_edit_save";
        if let Some(pulse) = fixture.pulse.take() {
            if pulse.synthetic {
                let _ = world.despawn(pulse.entity);
            } else if let Ok(mut button) = world.get_entity_mut(pulse.entity) {
                button.insert((
                    UiInteraction::None,
                    feathrise_editor_ui::EditorButtonClick::default(),
                ));
            }
        }
        if matches!(fixture.phase, Phase::Complete | Phase::Failed) {
            return;
        }
        if fixture.phase == Phase::Waiting {
            if !start {
                return;
            }
            // 只有首次进入依赖场景就绪；预设页按原行为暂停场景相机，后续不能以该相机门挂住自己。
            fixture.started = Instant::now();
            if fixture.checks_surface_layer_startup() {
                match scene_validation::check_surface_startup_before_open(world) {
                    Ok(()) => {
                        let phase = if fixture.surface_tree_startup.is_some() {
                            Phase::SelectSurfaceTreeLayer
                        } else {
                            Phase::OpenSculptModule
                        };
                        fixture.advance(phase);
                    }
                    Err(error) => fixture.fail(error),
                }
                return;
            }
            let mut presets = Vec::with_capacity(Domain::ALL.len());
            for domain in Domain::ALL {
                match domains::catalog(world, domain, None) {
                    Ok(Some(fact)) => presets.push(PresetProof::baseline(domain, fact,
                        fixture.edit.then(|| format!("作者验收·{}·{}", fixture.marker, domain.label())))),
                    Ok(None) => return,
                    Err(error) => {
                        fixture.fail(error);
                        return;
                    }
                }
            }
            fixture.report.presets = presets;
            if fixture.edit {
                fixture.advance(Phase::OpenSculptModule);
            } else {
                fixture.report.complete = true;
                fixture.advance(Phase::Complete);
            }
            return;
        }
        fixture.phase_frames = fixture.phase_frames.saturating_add(1);
        if fixture.started.elapsed() > Duration::from_secs(180) {
            if let Some(tree) = fixture.surface_tree_startup.as_ref() {
                let phase = fixture.phase;
                let detail = tree.diagnostic(world);
                let status = domains::status(world, Domain::Surface);
                fixture.fail(format!("地表场景树验收超时，阶段{phase:?}：{detail} {status}"));
                return;
            }
            let domain = Domain::ALL[fixture.index];
            let phase = fixture.phase;
            fixture.fail(format!(
                "原{}作者验收超时，阶段{phase:?}：{}",
                domain.label(),
                domains::status(world, domain)
            ));
            return;
        }
        if fixture.phase == Phase::OpenSculptModule {
            if !domains::input_blocked(world) && let Some(entity) = scene_validation::sculpt_module_button(world) {
                pulse_existing_button(world, &mut fixture, entity);
                fixture.advance(Phase::OpenSurfaceBrush);
            }
            return;
        }
        if fixture.phase == Phase::WaitSurfacePaint {
            match scene_validation::advance_surface_comparison(world) {
                Some(Ok(proof)) => {
                    let tree = fixture.report.surface_layer_startup.as_mut().expect("实刷前已记录样面");
                    if tree["brush_reference"]["preset"] != proof["preset"] {
                        fixture.fail("正式场景实刷和样面取证所用的已保存地表配方不同");
                        return;
                    }
                    tree["painted_scene"] = proof;
                    fixture.report.complete = true;
                    fixture.advance(Phase::Complete);
                }
                Some(Err(error)) => fixture.fail(error),
                None => {}
            }
            return;
        }
        if fixture.checks_surface_layer_startup()
            && matches!(fixture.phase, Phase::OpenSurfaceBrush | Phase::WaitSurfaceLayers | Phase::SelectSurfaceTreeLayer)
        {
            let result = match fixture.phase {
                Phase::OpenSurfaceBrush => {
                    if !domains::input_blocked(world) && let Some(entity) = scene_validation::surface_page_button(world) {
                        pulse_existing_button(world, &mut fixture, entity);
                        fixture.advance(Phase::WaitSurfaceLayers);
                    }
                    Ok(None)
                }
                Phase::WaitSurfaceLayers => scene_validation::observe_surface_startup(world),
                Phase::SelectSurfaceTreeLayer => fixture.surface_tree_startup.as_mut()
                    .expect("场景树启动专项已启用").advance(world),
                _ => Ok(None),
            };
            match result {
                Ok(Some(proof)) if tree_preset => {
                    // 预设页由树行入口打开后，交回原多功能滑块和公共保存验收。
                    let result = proof["preset_id"].as_str().ok_or_else(|| "地表作者层缺少引用的预设身份".into())
                        .and_then(|id| domains::catalog(world, Domain::Surface, Some(id)))
                        .and_then(|fact| fact.ok_or_else(|| "地表预设目录尚未采用".into()));
                    match result {
                        Ok(fact) => {
                            let name = Some(fact.name.clone());
                            fixture.report.presets.push(PresetProof::baseline(Domain::Surface, fact, name));
                            fixture.report.surface_layer_startup = Some(proof);
                            fixture.advance(Phase::WaitOpen);
                        }
                        Err(error) => fixture.fail(error),
                    }
                }
                Ok(Some(proof)) => {
                    fixture.report.surface_layer_startup = Some(proof);
                    fixture.report.complete = true;
                    fixture.advance(Phase::Complete);
                }
                Ok(None) => {}
                Err(error) => fixture.fail(error),
            }
            return;
        }
        let domain = Domain::ALL[fixture.index];
        let id = fixture.report.presets[fixture.index].stable_id.clone();
        let expected = fixture.report.presets[fixture.index]
            .expected_name
            .clone()
            .expect("编辑模式冻结预期名称");
        let step = (|| -> Result<(), String> {
            match fixture.phase {
                Phase::OpenSurfaceBrush => {
                    if !domains::input_blocked(world)
                        && let Some(entity) = scene_validation::press_surface_brush_mode(world)?
                    {
                        fixture.pulse = Some(Pulse {
                            entity,
                            synthetic: false,
                        });
                        fixture.advance(Phase::WaitBrushField);
                    }
                }
                Phase::WaitBrushField => {
                    if let Some((field, radius)) = scene_validation::surface_brush_radius(world)
                        && let Some(gesture) =
                            domains::TileGesture::for_field(world, field, MouseButton::Left, 96.0)
                    {
                        fixture.report.brush_radius_before = Some(radius);
                        fixture.tile_gesture = Some(gesture);
                        fixture.advance(Phase::WaitBrushRadius);
                    }
                }
                Phase::WaitBrushRadius => {
                    if fixture.tile_gesture.is_some() {
                        return Ok(());
                    }
                    let (field, radius) = scene_validation::surface_brush_radius(world)
                        .ok_or("笔刷滑块松开后地表工具已退回选择模式")?;
                    let before = fixture.report.brush_radius_before.ok_or("笔刷半径缺少按下前快照")?;
                    let displayed = world
                        .get::<feathrise_editor_ui::NumericInputValue>(field)
                        .and_then(|value| value.0.as_f32());
                    // 地表落笔使用场景工具的实际半径，拖动后必须与共享控件一致。
                    if radius <= before || displayed != Some(radius) {
                        return Err(format!(
                            "笔刷大小未写入实际绘制半径，初始 {before}，实际 {radius}，滑块 {displayed:?}"
                        ));
                    }
                    fixture.report.brush_radius_after = Some(radius);
                    fixture.advance(Phase::Select);
                }
                Phase::Select => {
                    if domains::input_blocked(world) {
                        return Ok(());
                    }
                    fixture.pulse = Some(domains::select(world, domain, &id)?);
                    fixture.advance(Phase::Open);
                }
                Phase::Open => {
                    if domains::input_blocked(world) {
                        return Ok(());
                    }
                    if let Some(pulse) = domains::open(world, domain, &id)? {
                        fixture.pulse = Some(pulse);
                        fixture.advance(Phase::WaitOpen);
                    }
                }
                Phase::WaitOpen => {
                    // 保存计时只经公共滑块精确输入同一个数值。布局验收仍需覆盖实时拖动。
                    let (delta, next) = if fixture.measure_surface_save && fixture.layout_capture.is_none() {
                        (0.0, Phase::WaitTileFocus)
                    } else {
                        (96.0, Phase::WaitEnlarge)
                    };
                    if let Some(tab) = domains::tab(world, domain, &id)
                        && let Some(gesture) = domains::TileGesture::new(world, tab.id, MouseButton::Left, delta)
                    {
                        let fixture = &mut *fixture;
                        if let Some(capture) = fixture.layout_capture.as_mut()
                            && !capture.drive(world, &mut fixture.report.layout_captures)?
                        {
                            return Ok(());
                        }
                        fixture.tab = Some(tab.id);
                        fixture.tile_gesture = Some(gesture);
                        let index = fixture.index;
                        fixture.report.presets[index].author_revision_before = tab.revision;
                        fixture.advance(next);
                    }
                }
                Phase::WaitEnlarge | Phase::WaitShrink | Phase::WaitSensitivity => {
                    if fixture.tile_gesture.is_some() {
                        return Ok(());
                    }
                    let tab = domains::tab(world, domain, &id).ok_or("平铺尺寸标签已关闭")?;
                    let baseline = fixture.report.presets[fixture.index].tile_meters_before;
                    let (expected_meters, button, delta, next) = match fixture.phase {
                        Phase::WaitEnlarge => (baseline * 2.0, MouseButton::Left, -96.0, Phase::WaitShrink),
                        Phase::WaitShrink => (baseline, MouseButton::Right, 48.0, Phase::WaitSensitivity),
                        _ => (baseline, MouseButton::Left, 0.0, Phase::WaitTileFocus),
                    };
                    let tolerance = 0.001;
                    if (tab.tile_meters - expected_meters).abs() > tolerance {
                        return Err(format!(
                            "滑块松开后草稿未采用预期米数，预期 {expected_meters}，实际 {}",
                            tab.tile_meters
                        ));
                    }
                    let Some(gesture) = domains::TileGesture::new(world, tab.id, button, delta) else {
                        return Ok(()); // 松开导致正文重建，等复用后的字段完成实际布局。
                    };
                    let fixture = &mut *fixture;
                    if fixture.phase == Phase::WaitEnlarge
                        && let Some(capture) = fixture.layout_capture.as_mut()
                        && !capture.capture_enlarged(
                            world,
                            &mut fixture.report.layout_captures,
                            8.0 / expected_meters,
                        )?
                    {
                        return Ok(());
                    }
                    let phase = fixture.phase;
                    let index = fixture.index;
                    let proof = &mut fixture.report.presets[index];
                    match phase {
                        Phase::WaitEnlarge => proof.tile_meters_enlarged = Some(tab.tile_meters),
                        Phase::WaitShrink => proof.tile_meters_shrunk = Some(tab.tile_meters),
                        _ => {
                            let sensitivity = gesture.sensitivity();
                            if (sensitivity - 2.0).abs() >= 0.0001 {
                                return Err(format!(
                                    "右拖松开后滑块灵敏度未正确提交，预期 2.0，实际 {sensitivity}"
                                ));
                            }
                            proof.tile_scrub_sensitivity = Some(sensitivity);
                        }
                    }
                    fixture.tile_gesture = Some(gesture);
                    fixture.advance(next);
                }
                Phase::WaitTileFocus => {
                    if fixture.tile_gesture.is_none() {
                        domains::submit_tile_meters(world, fixture.tab.unwrap(), EXACT_METERS)?;
                        fixture.advance(Phase::WaitTextureScale);
                    }
                }
                Phase::WaitTextureScale => {
                    if tree_preset {
                        if let Some(tab) = domains::tab(world, domain, &id)
                            && tab.tile_meters == EXACT_METERS && tab.dirty && tab.name == expected
                        {
                            if fixture.surface_paint {
                                let tree = fixture.surface_tree_startup.as_mut().expect("树行预设已取证");
                                let Some(proof) = tree.capture_preset_brush_reference(world, tab.id)? else { return Ok(()); };
                                fixture.report.surface_layer_startup.as_mut().expect("树行预设已取证")
                                    ["brush_reference"] = proof;
                            }
                            let index = fixture.index;
                            fixture.report.presets[index].author_revision_after = tab.revision;
                            fixture.advance(Phase::Save);
                        }
                        return Ok(());
                    }
                    if domains::tab(world, domain, &id)
                        .is_some_and(|tab| tab.tile_meters == EXACT_METERS)
                        && let Some(pulse) = domains::open_textures(world)
                    {
                        fixture.pulse = Some(pulse);
                        fixture.advance(Phase::Text);
                    }
                }
                Phase::Text => {
                    if !domains::name_active(world) {
                        fixture.pulse = domains::focus_name(world);
                        return Ok(());
                    }
                    if domains::edit_name(world, domain, fixture.tab.unwrap(), &expected) {
                        let index = fixture.index;
                        fixture.report.presets[index].original_text_field_used = true;
                        fixture.advance(Phase::WaitBuffer);
                    }
                }
                Phase::WaitBuffer => {
                    if domains::buffer_matches(world, domain, fixture.tab.unwrap(), &expected) {
                        domains::submit_name(world)?;
                        fixture.advance(Phase::WaitCommit);
                    }
                }
                Phase::WaitCommit => {
                    let tab = domains::tab(world, domain, &id).ok_or("原预设草稿意外关闭")?;
                    let index = fixture.index;
                    if tab.name == expected
                        && tab.dirty
                        && tab.revision != fixture.report.presets[index].author_revision_before
                    {
                        fixture.report.presets[index].author_revision_after = tab.revision;
                        fixture.advance(Phase::Save);
                    }
                }
                Phase::Save => {
                    let material_before = if fixture.measure_surface_save {
                        let Some(material) = scene_validation::active_surface_material(world) else { return Ok(()); };
                        Some(material)
                    } else { None };
                    if !domains::input_blocked(world)
                        && let Some(pulse) = domains::save(world, domain)
                    {
                        fixture.surface_save_timing = material_before.map(|material_before| resources::SurfaceSaveTiming {
                            clicked: Instant::now(),
                            material_before,
                        });
                        let index = fixture.index;
                        fixture.report.presets[index].original_save_button_used = true;
                        fixture.pulse = Some(pulse);
                        fixture.advance(Phase::WaitSave);
                    }
                }
                Phase::WaitSave => {
                    record_surface_save_timing(world, &mut fixture, &id, EXACT_METERS);
                    let tab =
                        domains::tab(world, domain, &id).ok_or("保存中的原预设草稿意外关闭")?;
                    let fact = domains::catalog(world, domain, Some(&id))?.ok_or("保存期间原目录尚未就绪")?;
                    let index = fixture.index;
                    if tree_preset && let Some((phase, amber, disabled)) = domains::save_visual(world, &id) {
                        let feedback = &mut fixture.report.surface_layer_startup.as_mut()
                            .expect("预设直达已确认打开")["preset_save_feedback"];
                        if phase != "idle" {
                            if !disabled || amber < 0.16 {
                                return Err(format!("地表保存阶段 {phase} 的按钮未维持禁用琥珀色"));
                            }
                            let moved = feedback[phase]["varying"].as_bool().unwrap_or(false)
                                || feedback[phase]["last_amber"].as_f64().is_some_and(|last| {
                                    (last - f64::from(amber)).abs() > 0.0001
                                });
                            feedback[phase] = serde_json::json!({"last_amber": amber, "varying": moved, "disabled": true});
                        } else if !tab.dirty && !tab.writing {
                            feedback["idle"] = serde_json::json!({"amber": amber, "disabled": disabled});
                        }
                    }
                    if fact.tile_meters == EXACT_METERS
                        && save_confirmed(&fixture.report.presets[index], &tab, &fact, &expected)
                    {
                        let proof = &mut fixture.report.presets[index];
                        proof.name_after = fact.name;
                        proof.tile_meters_after = fact.tile_meters;
                        proof.catalog_hash_after = fact.hash;
                        proof.write_confirmed = true;
                        fixture.advance(Phase::Close);
                    } else if !tab.writing && tab.dirty && fixture.phase_frames > 3 {
                        return Err(format!(
                            "原{}保存未完成：{}",
                            domain.label(),
                            domains::status(world, domain)
                        ));
                    }
                }
                Phase::Close => {
                    if !domains::input_blocked(world)
                        && let Some(pulse) = domains::close(world, domain, &id)
                    {
                        fixture.pulse = Some(pulse);
                        fixture.advance(Phase::WaitClose);
                    }
                }
                Phase::WaitClose => {
                    if domains::tab(world, domain, &id).is_none() {
                        if tree_preset {
                            let Some(returned) = fixture.surface_tree_startup.as_ref()
                                .expect("预设直达验证已加载").observe_preset_return(world)? else { return Ok(()); };
                            fixture.report.surface_layer_startup.as_mut().expect("预设直达已确认打开")
                                ["preset_return"] = returned;
                        }
                        record_surface_save_timing(world, &mut fixture, &id, EXACT_METERS);
                        if fixture.surface_save_timing.is_some() {
                            return Ok(());
                        }
                        let index = fixture.index;
                        fixture.report.presets[index].tab_closed = true;
                        fixture.tab = None;
                        if fixture.surface_paint {
                            // 在确认相机和笔刷已从预设标签恢复后，另起原场景中的真实绘制对照。
                            scene_validation::begin_surface_comparison(world)?;
                            fixture.started = Instant::now();
                            fixture.advance(Phase::WaitSurfacePaint);
                            return Ok(());
                        }
                        fixture.index += 1;
                        if fixture.index == Domain::ALL.len() {
                            fixture.report.complete = true;
                            fixture.advance(Phase::Complete);
                        } else {
                            fixture.advance(Phase::Select);
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(error) = step {
            fixture.fail(error);
        }
    });
}

/// 目录异步采用可能早于正式地形。预设页暂停场景相机时也记录返回后才就绪的实际材质。
#[cfg(feature = "validation")]
fn record_surface_save_timing(world: &mut World, fixture: &mut NativeAuthoringValidation, id: &str, meters: f32) {
    let Some(timing) = fixture.surface_save_timing.as_ref() else { return; };
    let Some((tab, published)) = world.resource::<feathrise_editor_surface_model::SurfacePresetEditorState>()
        .last_write_published else { return; };
    if Some(tab) != fixture.tab || published < timing.clicked
        || world.resource::<feathrise_scene_content::SurfacePresetRegistry>().resolve(id)
            .is_none_or(|preset| preset.tile_meters != meters)
    {
        return;
    }
    let Some(material) = scene_validation::active_surface_material(world)
        .filter(|material| material.2 != timing.material_before.2) else { return; };
    let applied = Instant::now();
    let scene_camera = world.resource::<feathrise_editor_scene::game_authoring::scene_api::resources::SceneEditorViewportState>().camera;
    fixture.report.surface_layer_startup.as_mut().expect("地表保存计时需要预设直达")
        ["preset_save_timing"] = serde_json::json!({
            "click_to_disk_ms": (published - timing.clicked).as_secs_f64() * 1000.0,
            "disk_to_scene_material_ms": (applied - published).as_secs_f64() * 1000.0,
            "scene_material_before": format!("{:?}", timing.material_before.1),
            "scene_material_after": format!("{:?}", material.1),
            "surface_generation_before": timing.material_before.0,
            "surface_generation_after": material.0,
            "scene_camera_active_at_adoption": world.get::<Camera>(scene_camera).is_some_and(|camera| camera.is_active),
        });
    fixture.surface_save_timing = None;
}

/// 原后台成功回执、当前稳定ID、正式目录新摘要必须同时成立，不能把内存名字变了算作保存。
fn save_confirmed(
    proof: &PresetProof,
    tab: &types::TabFact,
    fact: &types::CatalogFact,
    expected: &str,
) -> bool {
    !tab.dirty
        && !tab.writing
        && tab.name == expected
        && fact.name == expected
        && tab.tile_meters == fact.tile_meters
        && fact.id == proof.stable_id
        && fact.hash != proof.catalog_hash_before
        && tab.hash == fact.hash
        // 地表实际UI修订在保存采用时也会增长；确认完整内容与新基线，不伪造领域修订。
        && tab.revision >= proof.author_revision_after
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_surface_model::SurfacePresetEditorState;
    use feathrise_scene_content::SurfacePresetDescriptor;

    pub(crate) fn dirty_surface_fixture() -> SurfacePresetEditorState {
        use feathrise_editor_surface_model::types::{SurfaceDraft, SurfaceDraftMode};
        // 真实普通作者类型和基线差异；不使用临时游戏预设或人为dirty标记。
        let descriptor = SurfacePresetDescriptor {
            id: "close-surface".into(),
            aliases: Vec::new(),
            label: "未保存地表".into(),
            base_color_srgba: [0.5, 0.5, 0.5, 1.0],
            base_color_texture_path: None,
            normal_texture_path: None,
            arm_height_texture_path: None,
            tile_meters: 2.0,
            normal_strength: 1.0,
            normal_y_flip: false,
            height_blend_strength: 0.0,
            perceptual_roughness: 0.8,
            metallic: 0.0,
            crater_response: 1.0,
            projection: feathrise_scene_content::SurfaceProjection::WorldXz,
        };
        let mut state = SurfacePresetEditorState::default();
        state.open_draft(SurfaceDraft::new(
            SurfaceDraftMode::Edit {
                original_id: descriptor.id.clone(),
            },
            descriptor,
        ));
        state.tabs[0].draft.descriptor.label.push_str("·修改");
        state
    }

    #[test]
    fn authoring_proof_rejects_unsaved_stale_and_different_identity() {
        let proof = PresetProof {
            domain: Domain::Surface,
            stable_id: "item".into(),
            name_before: "旧".into(),
            name_after: "新".into(),
            tile_meters_before: 4.0,
            tile_meters_after: 6.25,
            tile_meters_enlarged: Some(8.0),
            tile_meters_shrunk: Some(4.0),
            tile_scrub_sensitivity: Some(2.0),
            expected_name: Some("新".into()),
            catalog_hash_before: "old".into(),
            catalog_hash_after: "old".into(),
            author_revision_before: 1,
            author_revision_after: 2,
            original_text_field_used: true,
            original_save_button_used: true,
            write_confirmed: false,
            tab_closed: false,
        };
        let mut tab = types::TabFact {
            #[cfg(feature = "validation")]
            id: 1,
            name: "新".into(),
            tile_meters: 6.25,
            hash: "new".into(),
            revision: 2,
            dirty: false,
            writing: false,
        };
        let mut fact = types::CatalogFact {
            id: "item".into(),
            name: "新".into(),
            tile_meters: 6.25,
            hash: "new".into(),
        };
        assert!(save_confirmed(&proof, &tab, &fact, "新"));
        tab.writing = true;
        assert!(!save_confirmed(&proof, &tab, &fact, "新"));
        tab.writing = false;
        tab.dirty = true;
        assert!(!save_confirmed(&proof, &tab, &fact, "新"));
        tab.dirty = false;
        fact.id = "other".into();
        assert!(!save_confirmed(&proof, &tab, &fact, "新"));
        fact.id = "item".into();
        fact.hash = "old".into();
        tab.hash = "old".into();
        assert!(!save_confirmed(&proof, &tab, &fact, "新"));
    }
}
