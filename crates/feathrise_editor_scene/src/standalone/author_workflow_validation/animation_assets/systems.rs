//! 原动画动作/数值契约和磁盘热更的串行推进；每帧只轮询一个后台槽并核对小型结果。

use super::{io, resources::Fixture, types::*};
use crate::{
    asset_catalog::{EditorAssetCatalog, request_asset_reveal},
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorState},
    types::EditorAction,
    ui::{
        asset_preview::{
            AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, OpenAssetPreview, PickProjectAnimationClip,
            animation::workflow_validation as bridge,
        },
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    },
};
use feathrise_editor_animation_model::{media::{AssetPreviewContent, AssetPreviewPhase}, types::PoseTool};
#[cfg(feature = "validation")]
use feathrise_editor_animation_model::preview::PreviewRuntime;
use bevy::{
    gltf::Gltf,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready},
};
#[cfg(feature = "validation")]
use {
    crate::ui::{
        file_manager_validation::pointer_click,
        placement_transform::PlacementTransformField, scene_source_glb::SourceNodeInspector,
        sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarTabButton},
    },
    bevy::window::PrimaryWindow,
    feathrise_editor_animation_model::data::{ContentItem, ContentKind},
};
use serde_json::{Value, json};
#[cfg(feature = "validation")]
mod composition;
#[cfg(feature = "validation")]
mod material_slots;
#[cfg(feature = "validation")]
mod material_import;
#[cfg(feature = "validation")]
mod curve;
#[cfg(feature = "validation")]
mod timeline_tree;
#[cfg(feature = "validation")]
mod clip_timing;
#[cfg(feature = "validation")]
mod read_only_pixels;
use std::{path::PathBuf, time::{Duration, Instant}};

#[derive(Resource)]
struct ModeScreenshot(Task<Result<(), String>>);

pub(super) fn begin(world: &mut World) -> Result<(), String> {
    if !world.contains_resource::<Fixture>() {
        return Err("动画资产作者验收未显式启用".into());
    }
    if world.resource::<Fixture>().phase != Phase::Idle {
        return Err("动画资产作者验收已经开始，拒绝重复改写".into());
    }
    let paths = feathrise_editor_core::editor_project_paths().ok_or("动画验收缺少独立工程来源")?;
    let paths = Paths {
        project: paths.project_root().to_owned(),
        assets: paths.asset_root().to_owned(),
    };
    let server = world.resource::<AssetServer>();
    let animation = server.load::<Gltf>(ANIMATION);
    let model = server.load::<Gltf>(MODEL);
    let mesh = server.load::<Mesh>(format!("{MODEL}#Mesh0/Primitive0"));
    let material = server.load::<StandardMaterial>(format!("{MODEL}#Material0/std"));
    let image = server.load::<Image>(TEXTURE);
    let background = paths.clone();
    let mut state = world.resource_mut::<Fixture>();
    state.paths = Some(paths);
    state.started = Some(Instant::now());
    state.phase = Phase::Preparing;
    state.animation_handle = Some(animation);
    state.model_handle = Some(model);
    state.mesh_handle = Some(mesh);
    state.material_handle = Some(material);
    state.image_handle = Some(image);
    state.io = Some(IoTaskPool::get().spawn(async move { io::prepare(&background) }));
    Ok(())
}

pub(super) fn advance(world: &mut World) -> Option<Result<Value, String>> {
    if !world.contains_resource::<Fixture>() {
        return None;
    }
    world.resource_scope(|world,mut state:Mut<Fixture>|{
        if let Some((action,before))=state.pending_action.take(){
            let after=bridge::diagnostic_value(world);
            trace(&mut state,json!({"kind":"original_action_observed","action":action,"before":before,"after":after,"acceptance":"verified by the following selection/history/save phase, never inferred from pulse existence"}));
        }
        if let Some(pulse)=state.pulse.take(){let _=world.despawn(pulse);}
        if state.phase==Phase::Complete {return Some(Ok(state.report.clone().expect("完成阶段必须有完整报告")));}
        if state.phase==Phase::Failed {return Some(Err(state.error.clone().unwrap_or_else(||"动画资产作者验收未完成".into())));}
        if state.phase==Phase::Idle{return None;}
        if state.trace_phase!=Some(state.phase){
            let phase=state.phase;state.trace_phase=Some(phase);
            let expected=state.before.as_ref().map(|before|before.key_identity);
            trace(&mut state,json!({"kind":"phase","phase":format!("{phase:?}"),"expected_key":expected,"actual":bridge::diagnostic_value(world)}));
        }
        let step=(||->Result<(),String>{
            if state.started.is_some_and(|start|start.elapsed()>Duration::from_secs(180)){
                #[cfg(feature = "validation")]
                if state.phase==Phase::MaterialSlots {return Err(format!("材质槽验收超时：{}；{}",material_slots::diagnostic(world),bridge::diagnostic(world)));}
                #[cfg(feature = "validation")]
                if state.phase == Phase::MaterialImport {
                    return Err(format!("跨标签材质导入超时，{}，{}", material_import::diagnostic(world), bridge::diagnostic(world)));
                }
                #[cfg(feature = "validation")]
                if state.phase==Phase::ClipTiming {return Err(format!("动画时间编辑验收超时：{}；{}",clip_timing::diagnostic(world),bridge::diagnostic(world)));}
                if matches!(state.phase, Phase::OpenModel | Phase::MeshReload | Phase::MaterialReload | Phase::TextureReload) {
                    let evidence = json!({"initial":state.model_before, "mesh":state.model_mesh, "material":state.model_material,
                        "probe":bridge::model_probe(world, MODEL)?, "baseline":state.event_baseline, "events":state.events,
                        "document_ready":displayed_model_ready(world)});
                    return Err(format!("动画资产验收超时：{:?}；{}；{}",state.phase,evidence,bridge::diagnostic(world)));
                }
                return Err(format!("动画资产验收超时：{:?}；{}",state.phase,bridge::diagnostic(world)));
            }
            observe_events(world,&mut state)?;
            let paths=state.paths.as_ref().ok_or("动画资产验收缺少工程路径")?.clone();
            let source=paths.assets.join(ANIMATION);
            let identity=state.before.as_ref().map(|before|before.key_identity);
            match state.phase {
                Phase::Preparing=>{
                    let Some(result)=state.io.as_mut().and_then(check_ready)else{return Ok(());};state.io=None;
                    let IoResult::Prepared(prepared)=result?else{return Err("动画资产准备回执身份不符".into());};
                    state.disk_before=prepared.animation_sha256;state.model_bytes=Some(prepared.model);state.texture_bytes=Some(prepared.texture);
                    state.unanimated_model_sha256 = prepared.unanimated_model_sha256;
                    #[cfg(feature = "validation")]
                    if material_import::start_if_enabled(world)? {
                        state.phase = Phase::MaterialImport;
                        return Ok(());
                    }
                    reveal_asset(world, ANIMATION)?;
                    state.phase=Phase::OpenAnimation;
                }
                Phase::OpenAnimation=>{
                    if !expanded_model_ready(world, ANIMATION) { return Ok(()); }
                    #[cfg(feature = "validation")]
                    if super::composition_reopen() {
                        state.created_clip_proof = Some(json!({}));
                        composition::reopen(world)?;
                        state.phase = Phase::Composition;
                        return Ok(());
                    }
                    #[cfg(feature = "validation")]
                    if std::env::var("FEATHRISE_CLIP_TIMING_VALIDATION").as_deref() == Ok("reopen") {
                        state.phase = Phase::ReopenClipTiming;
                        return Ok(());
                    }
                    let Some(probe)=bridge::animation_document_probe(world,&source,None)?else{return Ok(());};
                    if probe.dirty||probe.cursor!=0||probe.key.value.len()!=3{return Err("动画验收必须从本工程干净平移通道开始".into());}
                    let author = world.resource::<AnimationEditorState>();
                    if author.editable() || author.can_edit_selected() {
                        return Err("直接打开 GLB 时已有动画编辑资格".into());
                    }
                    if author.current().is_some_and(|session| session.timeline_open) {
                        return Err("普通打开 GLB 时不应自动展开动画时间轴".into());
                    }
                    // 先确认本标签的时间轴布局已收起，再单独读回窗口，检查当前模型的实际像素。
                    if !bridge::input_ready(world) || bridge::timeline_ruler(world).is_some() { return Ok(()); }
                    state.before = Some(probe);
                    state.phase = Phase::CaptureReadOnly;
                }
                Phase::CaptureReadOnly => {
                    if bridge::pose_toolbar_visible(world)? {
                        return Err("只读 GLB 预览显示了动画姿势工具栏".into());
                    }
                    #[cfg(not(feature = "validation"))]
                    capture_mode(world, "animation-read-only.png")?;
                    state.phase = Phase::ReadOnlyScreenshot;
                }
                Phase::ReadOnlyScreenshot => {
                    if !bridge::input_ready(world) { return Ok(()); }
                    #[cfg(feature = "validation")]
                    {
                        let author = world.resource::<AnimationEditorState>();
                        if author.editable() || author.can_edit_selected() || author.timeline_shown()
                            || bridge::timeline_ruler(world).is_some() || bridge::pose_toolbar_visible(world)?
                        {
                            return Err("普通 GLB 像素验收期间意外进入了动画编辑".into());
                        }
                        let Some(proof) = read_only_pixels::advance(world, ANIMATION)? else { return Ok(()); };
                        trace(&mut state, json!({"kind":"read_only_pixels", "proof":proof}));
                    }
                    #[cfg(not(feature = "validation"))]
                    if !mode_captured(world)? { return Ok(()); }
                    if cfg!(feature="validation") && super::timeline_fixture_enabled() {
                        reveal_asset(world, TIMELINE_ANIMATION)?;
                        state.phase = Phase::TimelineTree;
                    } else {
                        reveal_asset(world, ANIMATION)?;
                        state.phase = Phase::PickClip;
                    }
                }
                #[cfg(feature = "validation")]
                Phase::TimelineTree => {
                    if timeline_tree::advance(world, &mut state, &paths)? {
                        if super::pose_weights_only() {
                            state.report = Some(json!({"passed":true, "timeline_tree":state.timeline_tree_proof}));
                            state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                            state.phase = Phase::ReturnAfterFocusedValidation;
                        } else {
                            reveal_asset(world, ANIMATION)?;
                            state.phase = Phase::ReopenAnimation;
                        }
                    }
                }
                Phase::ReopenAnimation => {
                    if expanded_model_ready(world, ANIMATION)
                        && world.resource::<AnimationEditorState>().source() == Some(source.as_path())
                        && bridge::input_ready(world)
                    {
                        #[cfg(feature = "validation")]
                        { state.phase = Phase::RestoreFileBrowser; }
                        #[cfg(not(feature = "validation"))]
                        { state.phase = Phase::PickClip; }
                    }
                }
                #[cfg(feature = "validation")]
                Phase::RestoreFileBrowser => {
                    if state.click.is_none() && world.resource::<SceneEditorSidebarState>().assets_browser_visible() {
                        state.phase = Phase::PickClip;
                    } else {
                        // 打开 GLB 会切到场景树；经原窗口页签返回文件列表，并等待点击完整释放。
                        click_window_button(world, &mut state, "RestoreFileBrowser", |world| {
                            world.query::<(Entity, &SceneEditorSidebarTabButton)>().iter(world).find_map(|(entity, tab)| {
                                (tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                                    && crate::standalone::validation_fixture::ui_visible(world, entity)).then_some(entity)
                            })
                        })?;
                    }
                }
                Phase::PickClip => {
                    if !bridge::input_ready(world) || !world.resource::<SceneEditorSidebarState>().assets_browser_visible() { return Ok(()); }
                    // 生产目录会拒收失焦时的选片事件，窗口实际获得焦点后再发出本次输入。
                    if !world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>().single(world)
                        .is_ok_and(|window| window.focused) { return Ok(()); }
                    // 与普通文件列表的动作行提交同一入口，打开文件本身仍然只提供预览。
                    record_action(world, &mut state, "PickProjectClip");
                    world.write_message(PickProjectAnimationClip { asset_path: ANIMATION.into(), clip_index: 0, target: None });
                    state.phase = Phase::SelectClip;
                }
                Phase::SelectClip => {
                    #[cfg(feature = "validation")]
                    let click_pending = state.click.is_some();
                    #[cfg(not(feature = "validation"))]
                    let click_pending = false;
                    if !click_pending {
                        let author = world.resource::<AnimationEditorState>();
                        if author.editable() { return Err("选择动作不应自动进入编辑".into()); }
                        if !author.can_edit_selected() || !bridge::input_ready(world) { return Ok(()); }
                    }
                    // 关闭会立即撤销选片资格；已按下的鼠标仍须沿原路径完成释放。
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::CloseTimeline)? {
                        state.phase = Phase::TimelineClosed;
                    }
                }
                Phase::TimelineClosed => {
                    let author = world.resource::<AnimationEditorState>();
                    if author.current().is_none_or(|session| session.timeline_open)
                        || bridge::timeline_ruler(world).is_some() { return Ok(()); }
                    if !bridge::input_ready(world) || !world.resource::<SceneEditorSidebarState>().assets_browser_visible() { return Ok(()); }
                    // 复用同一个生产选片入口重新打开，不直接改时间轴状态。
                    record_action(world, &mut state, "ReopenProjectClip");
                    world.write_message(PickProjectAnimationClip { asset_path: ANIMATION.into(), clip_index: 0, target: None });
                    state.phase = Phase::SelectClipAfterReopen;
                }
                Phase::SelectClipAfterReopen => {
                    let author = world.resource::<AnimationEditorState>();
                    if author.editable() { return Err("重新选择动作不应自动进入编辑".into()); }
                    if !author.can_edit_selected() || !bridge::input_ready(world) { return Ok(()); }
                    // 切回动画文件后，等待当前工具栏按钮可点击，再通过窗口释放事件定位首帧。
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::FirstFrame)? {
                        state.phase = Phase::PauseSelectedClip;
                    }
                }
                Phase::PauseSelectedClip => {
                    let author = world.resource::<AnimationEditorState>();
                    if author.playing || author.position() != 0.0 || !bridge::input_ready(world) { return Ok(()); }
                    record_action(world, &mut state, "SelectChannel");
                    bridge::select_channel(world, identity.unwrap())?;
                    state.phase = Phase::SelectChannel;
                }
                Phase::SelectChannel=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    if !probe.channel_selected||!bridge::input_ready(world){return Ok(());}
                    state.pulse = command(world, &mut state, bridge::AnimationCommand::NextFrame)?;
                    state.phase = Phase::LocateInsertFrame;
                }
                Phase::LocateInsertFrame => {
                    let identity = identity.unwrap();
                    let Some(probe) = bridge::animation_probe(world, &source, Some(identity))? else { return Ok(()); };
                    if !probe.channel_selected || !bridge::input_ready(world) { return Ok(()); }
                    let Some(second) = bridge::animation_probe(world, &source, Some(bridge::KeyIdentity { key: 1, ..identity }))?
                        else { return Ok(()); };
                    if probe.position <= probe.key.time || probe.position >= second.key.time {
                        return Err("后帧未定位到自有夹具的两个真实关键帧之间".into());
                    }
                    state.insert_time = Some(probe.position);
                    // 经原动作输入提交一次预览期间的插帧，证明隐藏的写入入口也会拒绝。
                    state.pulse = command(world, &mut state, bridge::AnimationCommand::InsertKey)?;
                    state.phase = Phase::VerifyReadOnly;
                }
                Phase::VerifyReadOnly => {
                    let Some(probe) = bridge::animation_probe(world, &source, identity)? else { return Ok(()); };
                    let before = state.before.as_ref().unwrap();
                    if probe.cursor != before.cursor || probe.history_len != before.history_len
                        || probe.dirty || probe.key != before.key
                        || world.resource::<AnimationEditorState>().editable()
                    {
                        return Err("预览中的插帧命令修改了动画".into());
                    }
                    if !bridge::input_ready(world) { return Ok(()); }
                    state.phase = Phase::ClickEnterEditMode;
                }
                Phase::ClickEnterEditMode => {
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::ToggleEditing)? {
                        state.phase = Phase::EnterEditMode;
                        #[cfg(feature = "validation")]
                        if std::env::var("FEATHRISE_CLIP_TIMING_VALIDATION").as_deref() == Ok("1") {
                            state.phase = Phase::ClipTiming;
                        }
                    }
                }
                #[cfg(feature = "validation")]
                Phase::MaterialImport => {
                    if let Some(proof) = material_import::advance(world, &mut state, &paths)? {
                        state.report = Some(json!({"passed":true, "source_asset_root":paths.assets,
                            "material_import":proof, "stage_and_action_trace":state.trace}));
                        state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                        state.phase = Phase::ReturnAfterFocusedValidation;
                    }
                }
                #[cfg(feature = "validation")]
                Phase::ClipTiming | Phase::ReopenClipTiming => {
                    if let Some(proof) = clip_timing::advance(world, &paths, state.phase == Phase::ReopenClipTiming)? {
                        state.report = Some(json!({"passed":true, "source_asset_root":paths.assets,
                            "clip_timing":proof, "timeline_tree":state.timeline_tree_proof, "sha256_on_open":state.disk_before}));
                        state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                        state.phase = Phase::ReturnAfterFocusedValidation;
                    }
                }
                #[cfg(feature = "validation")]
                Phase::ReturnAfterFocusedValidation => {
                    if crate::standalone::preview_ready_for(world, "M1-SAMPLE") {
                        state.phase = Phase::Complete;
                    }
                }
                Phase::EnterEditMode => {
                    // 原窗口依次点击旋转和移动，核对两个图标控制的是当前骨骼姿势工具。
                    if world.resource::<AnimationEditorState>().editable()
                        && bridge::pose_toolbar_visible(world)?
                        && click_animation_button(world, &mut state, bridge::AnimationCommand::RotatePose)?
                    {
                        state.phase = Phase::RotatePoseTool;
                    }
                }
                Phase::RotatePoseTool => {
                    if world.resource::<AnimationEditorState>().pose_tool == PoseTool::Rotate {
                        // 可见状态在释放时改变，后续点击阶段必须允许原鼠标流程完成收尾。
                        state.phase = Phase::ClickMovePoseTool;
                    }
                }
                Phase::ClickMovePoseTool => {
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::MovePose)? {
                        state.phase = Phase::MovePoseTool;
                    }
                }
                Phase::MovePoseTool => {
                    if world.resource::<AnimationEditorState>().pose_tool != PoseTool::Move { return Ok(()); }
                    let Some(probe) = bridge::animation_probe(world, &source, identity)? else { return Ok(()); };
                    let before = state.before.as_ref().unwrap();
                    if probe.dirty || probe.cursor != before.cursor || probe.history_len != before.history_len
                        || Some(probe.position) != state.insert_time
                    {
                        return Err("切换动画姿势工具后，原播放位置或编辑历史发生变化".into());
                    }
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::ToggleEditing)? {
                        state.phase = Phase::ExitPoseToolMode;
                    }
                }
                Phase::ExitPoseToolMode => {
                    if world.resource::<AnimationEditorState>().editable() { return Ok(()); }
                    if bridge::pose_toolbar_visible(world)? {
                        return Err("退出动画编辑后，动画姿势工具栏仍然显示".into());
                    }
                    state.phase = Phase::ReenterAfterPoseTools;
                }
                Phase::ReenterAfterPoseTools => {
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::ToggleEditing)? {
                        state.phase = Phase::InsertAfterPoseTools;
                    }
                }
                Phase::InsertAfterPoseTools => {
                    if world.resource::<AnimationEditorState>().editable()
                        && bridge::pose_toolbar_visible(world)?
                        && click_animation_button(world, &mut state, bridge::AnimationCommand::InsertKey)?
                    {
                        state.phase = Phase::VerifyInsertion;
                    }
                }
                Phase::VerifyInsertion => {
                    let identity = bridge::KeyIdentity { key: 1, ..identity.unwrap() };
                    let Some(probe) = bridge::animation_probe(world, &source, Some(identity))? else { return Ok(()); };
                    if !probe.dirty || probe.cursor != 1 || probe.history_len != 1
                        || Some(probe.key.time) != state.insert_time
                        || !world.resource::<AnimationEditorState>().editable()
                    {
                        return Err("显式进入动画编辑后，原插帧未在同一播放位置产生历史".into());
                    }
                    if !bridge::input_ready(world) || bridge::timeline_ruler(world).is_none() { return Ok(()); }
                    capture_mode(world, "animation-edit-mode.png")?;
                    state.phase = Phase::EditModeScreenshot;
                }
                Phase::EditModeScreenshot => {
                    if bridge::input_ready(world) && mode_captured(world)? { state.phase = Phase::ClickUndoInsertion; }
                }
                Phase::ClickUndoInsertion => {
                    if click_document_button(world, &mut state, EditorAction::Undo)? {
                        state.phase = Phase::UndoInsertion;
                    }
                }
                Phase::UndoInsertion => {
                    let identity = bridge::KeyIdentity { key: 1, ..identity.unwrap() };
                    let Some(probe) = bridge::animation_probe(world, &source, Some(identity))? else { return Ok(()); };
                    if probe.cursor != 0 { return Ok(()); }
                    if probe.dirty || Some(probe.key.time) == state.insert_time { return Err("撤销未移除新插入的帧".into()); }
                    state.phase = Phase::LocateKey;
                }
                Phase::LocateKey=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    if !probe.channel_selected||!bridge::input_ready(world){return Ok(());}
                    if !probe.key_selected {
                        state.pulse = command(world, &mut state, toward_key(&probe))?;
                        return Ok(());
                    }
                    #[cfg(feature = "validation")]
                    { state.phase = Phase::ClickPosition; }
                    #[cfg(not(feature = "validation"))]
                    return Err("属性栏输入需要显式 validation 构建".into());
                }
                #[cfg(feature = "validation")]
                Phase::ClickPosition => {
                    let field = SourceNodeInspector::animation_field(world, PlacementTransformField::TranslationX);
                    if click_property_button(world, &mut state, "ClickPositionX", field)? {
                        state.phase = Phase::TypePosition;
                    }
                }
                #[cfg(feature = "validation")]
                Phase::TypePosition => {
                    let field = SourceNodeInspector::animation_field(world, PlacementTransformField::TranslationX);
                    let value = state.before.as_ref().unwrap().key.value[0] + 0.25;
                    if crate::standalone::validation_fixture::type_numeric(world, field, &value.to_string())? {
                        record_action(world, &mut state, "NumericCommitX");
                        state.phase = Phase::Edit;
                    }
                }
                Phase::Edit=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    let before=state.before.as_ref().unwrap();
                    if probe.cursor==before.cursor{return Ok(());}
                    let mut expected=before.key.clone();expected.value[0]+=0.25;
                    if probe.cursor!=before.cursor+1||probe.history_len!=before.history_len+1||!probe.dirty||probe.key!=expected{return Err("原动画数值提交没有形成精确一笔历史".into());}
                    // 释放后历史按钮可能已生效。用独立阶段让窗口点击驱动完成收尾。
                    state.edited = Some(probe);
                    state.phase = Phase::ClickUndo;
                }
                Phase::ClickUndo => {
                    if click_document_button(world, &mut state, EditorAction::Undo)? {
                        state.phase = Phase::Undo;
                    }
                }
                Phase::Undo=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    let before=state.before.as_ref().unwrap();if probe.cursor!=before.cursor{return Ok(());}
                    if probe.key!=before.key||probe.dirty||probe.history_len!=before.history_len+1{return Err("原动画撤销未恢复完整关键帧及保存点".into());}
                    state.undone = Some(probe);
                    state.phase = Phase::ClickRedo;
                }
                Phase::ClickRedo => {
                    if click_document_button(world, &mut state, EditorAction::Redo)? {
                        state.phase = Phase::Redo;
                    }
                }
                Phase::Redo=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    let edited=state.edited.as_ref().unwrap();if probe.cursor!=edited.cursor{return Ok(());}
                    if probe.key!=edited.key||!probe.dirty{return Err("原动画重做未恢复同一关键帧修改".into());}
                    if !bridge::input_ready(world){return Ok(());}
                    state.redone=Some(probe);state.animation_event_baseline=state.events.animation;
                    if cfg!(feature="validation") && std::env::var("FEATHRISE_CURVE_VALIDATION").as_deref() == Ok("1") {
                        state.phase=Phase::Curve;
                    } else { state.phase = Phase::ClickSave; }
                }
                #[cfg(feature = "validation")]
                Phase::Curve => if curve::advance(world,&mut state,&source,identity.unwrap())? {
                    state.phase = Phase::ClickSave;
                },
                Phase::ClickSave => {
                    if click_document_button(world, &mut state, EditorAction::Save)? {
                        state.phase = Phase::Save;
                    }
                }
                Phase::Save=>{
                    let Some(probe)=bridge::animation_probe(world,&source,identity)?else{return Ok(());};
                    if let Some(Err(error))=probe.save_receipt.as_ref(){return Err(format!("原动画保存失败：{error}"));}
                    if probe.save_receipt!=Some(Ok(()))||probe.dirty{return Ok(());}
                    if probe.key!=state.curve_edit.as_ref().or(state.edited.as_ref()).unwrap().key{return Err("原动画保存回执与当前关键帧不一致".into());}
                    let identity=probe.key_identity;state.saved=Some(probe);
                    state.io=Some(IoTaskPool::get().spawn(async move{io::saved(&paths,identity)}));state.phase=Phase::ReadSaved;
                }
                Phase::ReadSaved=>{
                    let Some(result)=state.io.as_mut().and_then(check_ready)else{return Ok(());};state.io=None;
                    let IoResult::SavedAnimation{sha256,key}=result?else{return Err("动画落盘回执身份不符".into());};
                    if sha256==state.disk_before||key!=serde_json::to_value(&state.saved.as_ref().unwrap().key).map_err(|error|error.to_string())?{return Err("真实动画GLB没有保存原编辑后的关键帧".into());}
                    state.disk_after=sha256;state.disk_key=Some(key);
                    reveal_asset(world, MODEL)?;
                    state.phase = if super::super::animation_edit_only() { Phase::OpenUnanimatedModel } else { Phase::OpenModel };
                }
                Phase::OpenUnanimatedModel => {
                    if !expanded_model_ready(world, MODEL) { return Ok(()); }
                    let author = world.resource::<AnimationEditorState>();
                    if author.source() != Some(paths.assets.join(MODEL).as_path()) || author.busy() {
                        return Ok(());
                    }
                    let Some(document) = author.active_document() else { return Ok(()); };
                    if !document.clips.is_empty() || !author.can_create_clip() || author.editable() || author.can_edit_selected() {
                        return Err("打开零动画 GLB 应可新建动画，并保持只读".into());
                    }
                    state.phase = Phase::OpenCreateClipMenu;
                }
                Phase::OpenCreateClipMenu => {
                    #[cfg(feature = "validation")]
                    if !click_create_animation_menu(world, &mut state)? {
                        return Ok(());
                    }
                    state.phase = Phase::ClickCreateClip;
                }
                Phase::ClickCreateClip => {
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::CreateClip)? {
                        state.phase = Phase::VerifyCreatedClip;
                    }
                }
                Phase::VerifyCreatedClip => {
                    let Some(probe) = bridge::animation_probe(world, &paths.assets.join(MODEL), None)? else { return Ok(()); };
                    let author = world.resource::<AnimationEditorState>();
                    if author.active_document().is_none_or(|document| document.clips.len() != 1)
                        || !probe.dirty || probe.history_len != 1 || author.editable() || !author.can_edit_selected()
                    {
                        return Err("新建动画应选中唯一的草稿，并等待用户进入编辑".into());
                    }
                    if !author.timeline_shown() { return Err("新建动画应打开时间轴".into()); }
                    // 会话状态先于窗口布局变化；确认原时间轴控件可见后再继续点击编辑。
                    if bridge::timeline_ruler(world).is_none() { return Ok(()); }
                    state.phase = Phase::ClickEditCreatedClip;
                }
                Phase::ClickEditCreatedClip => {
                    if click_animation_button(world, &mut state, bridge::AnimationCommand::ToggleEditing)? {
                        state.phase = Phase::ClickManageCreatedClip;
                    }
                }
                Phase::ClickManageCreatedClip => {
                    #[cfg(not(feature = "validation"))]
                    return Err("动画原窗口按钮需要显式 validation 构建".into());
                    #[cfg(feature = "validation")]
                    if click_window_button(world, &mut state, "ClickManageClip", bridge::original_manage_button)? {
                        state.phase = Phase::CaptureClipMenu;
                    }
                }
                Phase::CaptureClipMenu => {
                    #[cfg(not(feature = "validation"))]
                    return Err("片段菜单截图需要显式 validation 构建".into());
                    #[cfg(feature = "validation")]
                    if bridge::original_duplicate_button(world).is_some_and(|button|
                        crate::standalone::validation_fixture::ui_visible(world, button)) {
                        capture_mode(world, "animation-clip-menu.png")?;
                        state.phase = Phase::WaitClipMenuScreenshot;
                    }
                }
                Phase::WaitClipMenuScreenshot => {
                    if mode_captured(world)? { state.phase = Phase::ClickDuplicateCreatedClip; }
                }
                Phase::ClickDuplicateCreatedClip => {
                    #[cfg(not(feature = "validation"))]
                    return Err("动画原窗口按钮需要显式 validation 构建".into());
                    #[cfg(feature = "validation")]
                    {
                        if state.click.is_none() {
                            let Some(button) = bridge::original_duplicate_button(world) else { return Ok(()); };
                            let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
                            let mut wheel_point = None;
                            // 管理菜单在窄窗口可以滚动，等真实拾取命中后再点击。
                            if !crate::ui::file_manager_validation::reveal_rules_control(world, window, button, &mut wheel_point)
                                || !crate::standalone::validation_fixture::ui_visible(world, button) { return Ok(()); }
                            let Some(position) = world.get::<UiGlobalTransform>(button).map(|transform| transform.translation.as_dvec2()) else { return Ok(()); };
                            crate::ui::file_manager_validation::move_cursor(world, window, position);
                            if world.get::<feathrise_editor_ui::UiInteraction>(button) != Some(&feathrise_editor_ui::UiInteraction::Hovered) { return Ok(()); }
                        }
                        if click_window_button(world, &mut state, "ClickDuplicateClip", bridge::original_duplicate_button)? {
                            state.phase = Phase::SaveCreatedClip;
                        }
                    }
                }
                Phase::SaveCreatedClip => {
                    let author = world.resource::<AnimationEditorState>();
                    let Some(document) = author.active_document() else { return Ok(()); };
                    if author.busy() || document.clips.len() == 1 { return Ok(()); }
                    if document.clips.len() != 2 || author.active_clip() != 1 || !author.editable() {
                        return Err("原复制动画按钮应将副本作为当前片段".into());
                    }
                    if click_document_button(world, &mut state, EditorAction::Save)? {
                        state.phase = Phase::ReadCreatedClip;
                    }
                }
                Phase::ReadCreatedClip => {
                    let Some(probe) = bridge::animation_probe(world, &paths.assets.join(MODEL), None)? else { return Ok(()); };
                    if let Some(Err(error)) = probe.save_receipt.as_ref() {
                        return Err(format!("原新建动画保存失败：{error}"));
                    }
                    if probe.save_receipt != Some(Ok(())) || probe.dirty { return Ok(()); }
                    if probe.history_len != 2 { return Err("复制片段应计入动画历史".into()); }
                    state.io = Some(IoTaskPool::get().spawn(async move { io::saved_created_clip(&paths) }));
                    state.phase = Phase::VerifyCreatedClipOnDisk;
                }
                Phase::VerifyCreatedClipOnDisk => {
                    let Some(result) = state.io.as_mut().and_then(check_ready) else { return Ok(()); };
                    state.io = None;
                    let IoResult::SavedCreatedClip { sha256, clip_names } = result? else {
                        return Err("新建动画落盘回执身份不符".into());
                    };
                    let before = state.unanimated_model_sha256.as_ref().ok_or("缺少零动画原始摘要")?;
                    if clip_names.len() != 2 || clip_names[1] != format!("{} 副本", clip_names[0]) || sha256 == *before {
                        return Err("保存后自有 GLB 应保留原动画和有独立名称的副本".into());
                    }
                    state.created_clip_proof = Some(json!({
                        "menu_screenshot":"animation-clip-menu.png",
                        "asset_path": MODEL, "disk_clip_count_before": 0, "disk_clip_count_after": clip_names.len(),
                        "disk_clip_names": clip_names, "duplicate_via_toolbar": true,
                        "created_read_only": true, "timeline_opened": true, "entered_edit_mode": true, "save_receipt": {"Ok": null},
                        "sha256_before": before, "sha256_after": sha256,
                    }));
                    #[cfg(feature = "validation")]
                    if std::env::var("FEATHRISE_GLB_COMPOSITION_VALIDATION").as_deref() == Ok("1") {
                        composition::start(world)?;
                        state.phase = Phase::Composition;
                        return Ok(());
                    }
                    #[cfg(feature = "validation")]
                    if material_slots::enabled() {
                        material_slots::start(world)?;
                        state.phase = Phase::MaterialSlots;
                        return Ok(());
                    }
                    state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                    state.phase = Phase::ReturnScene;
                }
                Phase::Composition => {
                    #[cfg(not(feature = "validation"))]
                    return Err("GLB 内容组合需要 validation 构建".into());
                    #[cfg(feature = "validation")]
                    if composition::advance(world,&mut state,&paths)? {
                        if super::composition_reopen() {
                            state.report = Some(json!({"passed":true,"reopened":state.created_clip_proof}));
                            // 宿主最后一张截图要求原工程场景恢复，与片段时间专项共用返回流程。
                            state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                            state.phase = Phase::ReturnAfterFocusedValidation;
                            return Ok(());
                        }
                        if material_slots::enabled() {
                            material_slots::start(world)?;
                            state.phase = Phase::MaterialSlots;
                            return Ok(());
                        }
                        state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                        state.phase = Phase::ReturnScene;
                    }
                }
                Phase::MaterialSlots => {
                    #[cfg(not(feature = "validation"))]
                    return Err("材质槽专项需要 validation 构建".into());
                    #[cfg(feature = "validation")]
                    if material_slots::advance(world,&mut state,&paths)? {
                        state.pulse = Some(crate::standalone::validation_fixture::request_scene_tab(world)?);
                        state.phase = Phase::ReturnScene;
                    }
                }
                Phase::OpenModel=>{
                    if !expanded_model_ready(world, MODEL) || !displayed_model_ready(world) { return Ok(()); }
                    let Some(probe)=bridge::model_probe(world,MODEL)?else{return Ok(());};
                    state.model_before=Some(probe);launch_write(&mut state,Mutation::Mesh)?;state.phase=Phase::MeshWrite;
                }
                Phase::MeshWrite|Phase::MaterialWrite|Phase::TextureWrite=>{
                    let Some(result)=state.io.as_mut().and_then(check_ready)else{return Ok(());};state.io=None;
                    let IoResult::Written{bytes,sha256}=result?else{return Err("资产热更写入回执身份不符".into());};
                    if state.phase==Phase::TextureWrite{state.texture_bytes=Some(bytes);state.texture_sha256=Some(sha256);state.phase=Phase::TextureReload;}
                    else{state.model_bytes=Some(bytes);state.model_sha256.push(sha256);state.phase=if state.phase==Phase::MeshWrite{Phase::MeshReload}else{Phase::MaterialReload};}
                }
                Phase::MeshReload=>{
                    let Some(probe)=bridge::model_probe(world,MODEL)?else{return Ok(());};let before=state.model_before.as_ref().unwrap();
                    let expected=before.positions.iter().map(|point|[point[0]*1.375,point[1],point[2]]).collect::<Vec<_>>();
                    if !projection_reloaded(world, before, &probe) || probe.positions != expected
                        || state.events.mesh <= state.event_baseline.mesh || state.events.gltf <= state.event_baseline.gltf { return Ok(()); }
                    state.model_mesh=Some(probe);launch_write(&mut state,Mutation::Material)?;state.phase=Phase::MaterialWrite;
                }
                Phase::MaterialReload=>{
                    let Some(probe)=bridge::model_probe(world,MODEL)?else{return Ok(());};let mesh=state.model_mesh.as_ref().unwrap();
                    if !projection_reloaded(world, mesh, &probe) || !near_color(probe.base_color_linear, COLOR)
                        || (probe.roughness - 0.45).abs() > 0.00001 || state.events.material <= state.event_baseline.material
                        || state.events.gltf <= state.event_baseline.gltf { return Ok(()); }
                    if probe.positions!=mesh.positions{return Err("材质热更意外改变原顶点".into());}
                    state.model_material=Some(probe);launch_write(&mut state,Mutation::Texture)?;state.phase=Phase::TextureWrite;
                }
                Phase::TextureReload=>{
                    let Some(probe)=bridge::model_probe(world,MODEL)?else{return Ok(());};
                    if !projection_reloaded(world, state.model_material.as_ref().unwrap(), &probe)
                        || probe.image_size != [2, 2] || probe.first_pixel != PIXEL
                        || state.events.image <= state.event_baseline.image { return Ok(()); }
                    if probe.positions!=state.model_mesh.as_ref().unwrap().positions||!near_color(probe.base_color_linear,COLOR){return Err("贴图热更意外回退Mesh或材质".into());}
                    state.model_texture=Some(probe);
                    state.pulse=Some(crate::standalone::validation_fixture::request_scene_tab(world)?);state.phase=Phase::ReturnScene;
                }
                Phase::ReturnScene=>{
                    if !crate::standalone::preview_ready_for(world,"M1-SAMPLE"){return Ok(());}
                    // 全量验收另核对文件观察器；动画专项只核对真实保存回执及写后文件。
                    if !super::super::animation_edit_only() && state.events.animation <= state.animation_event_baseline {
                        return Ok(());
                    }
                    state.report=Some(json!({
                        "passed":true,"source_asset_root":paths.assets,"animation_path":ANIMATION,"stage_and_action_trace":state.trace,
                        "animation":{"input":"Bevy WindowEvent clicks on the mode, pose tools, key insert and global save/undo/redo buttons; original hidden-action pulses and inspector keyboard input","before":state.before,"edited":state.edited,"undone":state.undone,"redone":state.redone,"saved":state.saved,"disk_key":state.disk_key,"sha256_before":state.disk_before,"sha256_after":state.disk_after,"modified_events_before_save":state.animation_event_baseline,"modified_events_after_save":state.events.animation,
                            "edit_gate":{"opened_read_only":true,"selected_read_only":true,"read_only_insert_rejected":true,"entered_edit_mode":true,"inserted_key":true,"insert_time":state.insert_time},
                            "pose_toolbar":{"hidden_in_preview":true,"rotate_selected":true,"move_selected":true,"history_unchanged":true,"hidden_after_exit":true}},
                        "created_clip":state.created_clip_proof, "curve_tangent":state.curve_edit,
                        "timeline_tree":state.timeline_tree_proof,
                        "asset_hot_reload":(!super::super::animation_edit_only()).then(|| json!({"input":"atomic writes to this owned project's GLB/PNG files; original watcher and loaders; no Assets mutation","model_path":MODEL,"texture_path":TEXTURE,"before":state.model_before,"mesh_reloaded":state.model_mesh,"material_reloaded":state.model_material,"texture_reloaded":state.model_texture,"model_sha256":state.model_sha256,"texture_sha256":state.texture_sha256,"modified_events":state.events})),
                        "scene_preview_restored":true,"not_verified":["physical timeline/pose dragging","Blender save callback","other formats and large assets","runtime consumption of probe unless a saved placement references it"]
                    }));state.phase=Phase::Complete;
                }
                _=>{}
            }
            Ok(())
        })();
        if let Err(error)=step{
            let recent=state.trace.iter().rev().take(4).collect::<Vec<_>>();
            let error=format!("{error}；最近原动作/阶段：{}",json!(recent));
            state.error=Some(error.clone());state.phase=Phase::Failed;return Some(Err(error));
        }
        if state.phase==Phase::Complete{Some(Ok(state.report.clone().unwrap()))}else{None}
    })
}

#[cfg(feature = "validation")]
fn click_create_animation_menu(world: &mut World, state: &mut Fixture) -> Result<bool, String> {
    click_window_button(world, state, "ClickAnimationMore", crate::ui::asset_preview::rigging_validation::viewport_more_button)
}

#[cfg(feature = "validation")]
fn click_animation_button(world: &mut World, state: &mut Fixture, action: bridge::AnimationCommand) -> Result<bool, String> {
    click_window_button(world, state, &format!("Click{action:?}"), |world| bridge::original_button(world, action))
}

/// 保存和历史命令由顶栏按当前文档分派，验收也必须点击同一入口。
#[cfg(feature = "validation")]
fn click_document_button(world: &mut World, state: &mut Fixture, action: EditorAction) -> Result<bool, String> {
    click_window_button(world, state, &format!("Click{action:?}"), |world| {
        crate::standalone::scene_format_validation::action_button(world, action)
    })
}

#[cfg(feature = "validation")]
fn click_window_button(
    world: &mut World, state: &mut Fixture, action: &str, button: impl FnOnce(&mut World) -> Option<Entity>,
) -> Result<bool, String> {
    let position = if let Some((position, _)) = state.click {
        position
    } else {
        if !bridge::input_ready(world) { return Ok(false); }
        let Some(entity) = button(world) else { return Ok(false); };
        let Some(transform) = world.get::<UiGlobalTransform>(entity) else { return Ok(false); };
        let position = transform.translation.as_dvec2();
        record_action(world, state, action);
        position
    };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world).map_err(|error| error.to_string())?;
    // 采用正常窗口鼠标路径。释放后由随后阶段确认状态变更，不把发出事件当作成功。
    Ok(pointer_click(world, &mut state.click, window, position, MouseButton::Left))
}

/// 属性栏按钮可能位于视口裁剪区外。沿用正式滚动容器，把控件移入窗口后才发送指针。
#[cfg(feature = "validation")]
fn click_property_button(world: &mut World, state: &mut Fixture, name: &str, button: Option<Entity>) -> Result<bool, String> {
    if state.click.is_some() { return click_window_button(world,state,name,|_|None); }
    let Some(button) = button else { return Ok(false); };
    if !crate::standalone::validation_fixture::ui_visible(world,button) {
        crate::standalone::validation_fixture::reveal_property_control(world,button)?;
        return Ok(false);
    }
    click_window_button(world,state,name,|_|Some(button))
}

/// 组合、材质与时间轴专项均从当前 GLB 的公共左树选资源，命中名称才会选中该行。
#[cfg(feature = "validation")]
fn tree_item(world: &mut World, kind: ContentKind, id: usize) -> Option<Entity> {
    let path = world.resource::<AnimationEditorState>().source()?.to_owned();
    crate::standalone::glb_tree_validation::visible_item(world, &path, ContentItem { kind, id })
}

#[cfg(feature = "validation")]
fn click_tree_item(world: &mut World, fixture: &mut Fixture, kind: ContentKind, id: usize) -> Result<bool, String> {
    let starting = fixture.click.is_none();
    let selected = crate::standalone::glb_tree_validation::select_item(world, &mut fixture.click, ContentItem { kind, id })?;
    if starting && fixture.click.is_some() { record_action(world, fixture, &format!("SelectTree{kind:?}{id}")); }
    Ok(selected)
}

/// 标签可能被横向裁剪，先用原窗口滚轮移入视区，再执行拖放或关闭。
#[cfg(feature = "validation")]
fn reveal_workspace_tab(world: &mut World, state: &mut Fixture, window: Entity, target: Entity, pending: &mut Option<f32>) -> Result<bool, String> {
    use bevy::{input::{mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase}, ui::RelativeCursorPosition};
    if crate::standalone::validation_fixture::ui_visible(world, target) { *pending = None; return Ok(true); }
    let Some(target_x) = world.get::<UiGlobalTransform>(target).map(|transform| transform.translation.x) else { return Ok(false); };
    let mut ancestor = target;
    for _ in 0..24 {
        let Some(parent) = world.get::<ChildOf>(ancestor) else { return Ok(false); };
        ancestor = parent.parent();
        if world.get::<crate::components::SceneEditorPresetTabScroll>(ancestor).is_none() { continue; }
        let Some((center, scale, scroll, maximum, hovered)) = (|| {
            let transform = world.get::<UiGlobalTransform>(ancestor)?;
            let node = world.get::<ComputedNode>(ancestor)?;
            let scroll = world.get::<ScrollPosition>(ancestor)?.x;
            let hovered = world.get::<RelativeCursorPosition>(ancestor)?.cursor_over();
            (!node.is_empty()).then_some((transform.translation, node.inverse_scale_factor(), scroll,
                ((node.content_size().x - node.size().x) * node.inverse_scale_factor()).max(0.0), hovered))
        })() else { return Ok(false); };
        if let Some(before) = *pending {
            if (scroll - before).abs() >= 0.01 { *pending = None; }
            return Ok(false); // 等原滚轮生效并更新布局，避免用旧坐标重复滚动。
        }
        let delta = (target_x - center.x) * scale;
        if ((scroll + delta).clamp(0.0, maximum) - scroll).abs() < 0.01 {
            return Err("目标标签不可见且无法通过标签栏滚动到达".into());
        }
        crate::ui::file_manager_validation::move_cursor(world, window, center.as_dvec2());
        if hovered {
            trace(state, json!({"kind":"reveal_workspace_tab", "scroll":scroll, "maximum":maximum, "delta":delta}));
            crate::standalone::validation_fixture::window_event(world, MouseWheel {
                window, unit: MouseScrollUnit::Pixel, x: 0.0, y: -delta, phase: TouchPhase::Moved,
            });
            *pending = Some(scroll);
        }
        return Ok(false);
    }
    Ok(false)
}

#[cfg(not(feature = "validation"))]
fn click_document_button(_: &mut World, _: &mut Fixture, _: EditorAction) -> Result<bool, String> {
    Err("顶栏文档命令验收需要显式 validation 构建".into())
}

#[cfg(not(feature = "validation"))]
fn click_animation_button(_: &mut World, _: &mut Fixture, _: bridge::AnimationCommand) -> Result<bool, String> {
    Err("动画原窗口按钮需要显式 validation 构建".into())
}

fn capture_mode(world: &mut World, filename: &'static str) -> Result<(), String> {
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("动画截图缺少自有目录")?);
    let path = output.join(filename);
    // 冻结原画布与编辑面板，等真实窗口回读写完再切换阶段。
    capture_window(world, move |image, commands| {
        let path = path.clone();
        commands.insert_resource(ModeScreenshot(IoTaskPool::get().spawn(async move {
            image.try_into_dynamic().map_err(|error| error.to_string())?
                .save(path).map_err(|error| error.to_string())
        })));
    });
    Ok(())
}

fn capture_window(world: &mut World, mut complete: impl FnMut(Image, &mut Commands) + Send + Sync + 'static) -> Entity {
    world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>, mut commands: Commands| {
        complete(event.image.clone(), &mut commands);
    }).id()
}

fn mode_captured(world: &mut World) -> Result<bool, String> {
    let Some(result) = world.get_resource_mut::<ModeScreenshot>().and_then(|mut screenshot| check_ready(&mut screenshot.0))
        else { return Ok(false); };
    result?;
    world.remove_resource::<ModeScreenshot>();
    Ok(true)
}

fn trace(state: &mut Fixture, value: Value) {
    // 有限输入证据固定64条；不积累逐帧日志，正常作者会话不会安装本夹具。
    eprintln!("动画作者验收：{value}");
    if state.trace.len() == 64 {
        state.trace.remove(0);
    }
    state.trace.push(value);
}

// 定位按钮按播放头寻找相邻键。正停在尚未选中的目标上时，先前进一步再回到该键。
fn toward_key(probe: &bridge::AnimationProbe) -> bridge::AnimationCommand {
    use bridge::AnimationCommand::{NextFrame, NextKey, PreviousKey};
    if probe.position > probe.key.time { PreviousKey }
    else if probe.position < probe.key.time { NextKey }
    else { NextFrame }
}

fn record_action(world: &mut World, state: &mut Fixture, action: &str) {
    let before = bridge::diagnostic_value(world);
    trace(
        state,
        json!({"kind":"original_action_requested","action":action,"before":before}),
    );
    state.pending_action = Some((action.into(), before));
}

fn command(
    world: &mut World,
    state: &mut Fixture,
    action: bridge::AnimationCommand,
) -> Result<Option<Entity>, String> {
    record_action(world, state, &format!("{action:?}"));
    bridge::command(world, action)
}

pub(in crate::standalone) fn reveal_asset(world: &mut World, path: &str) -> Result<(), String> {
    world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
        world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
            request_asset_reveal(&mut catalog, &mut editor, &mut world.resource_mut::<SceneEditorSidebarState>(), path)
        })
    })
}

pub(in crate::standalone) fn expanded_model_ready(world: &mut World, path: &str) -> bool {
    let media = world.resource::<AssetPreviewWorkspace>();
    if media.central_active && media.expanded.as_ref().is_some_and(|tab| tab.path == path) {
        let preview = world.resource::<AssetPreviewState>();
        return preview.selected_path.as_deref() == Some(path) && matches!(preview.content,
            AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            && preview.render_visible;
    }
    // 等文件定位与属性页采用后提交双击入口。旧中央标签可能仍在展示上一 GLB。
    if world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(path)
        && world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Assets
        && !world.resource::<EditorTextInputGuard>().block_shortcuts
        && !world.resource::<SceneEditorNumericScrubMouseGuard>().blocked()
    {
        world.write_message(OpenAssetPreview { path: path.into() });
    }
    false
}

/// 先等原始文件完成作者文档投影，避免把第一次临时根接管当成外部改写的结果。
fn displayed_model_ready(world: &World) -> bool {
    let editor = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    !editor.busy() && editor.document_snapshot().is_some_and(|document|
        preview.selected_path.as_deref() == Some(MODEL) && preview.displayed_model_document(&document).is_some())
}

/// 同一标签的完整草稿投影沿用建模代次，真实 Scene0 根与图元实体随文件版本更换。
/// 各阶段还必须收到原磁盘资源的 Modified 并核对更新后的几何、材质或贴图像素。
fn projection_reloaded(world: &World, before: &bridge::ModelProbe, current: &bridge::ModelProbe) -> bool {
    before.root != current.root && before.mesh_entity != current.mesh_entity && displayed_model_ready(world)
}

fn launch_write(state: &mut Fixture, mutation: Mutation) -> Result<(), String> {
    if state.io.is_some() {
        return Err("资产热更单槽仍忙，拒绝重叠IO".into());
    }
    let expected = if matches!(mutation, Mutation::Texture) {
        state.texture_bytes.clone()
    } else {
        state.model_bytes.clone()
    }
    .ok_or("资产热更缺少原字节")?;
    let paths = state.paths.as_ref().unwrap().clone();
    state.event_baseline = state.events.clone();
    state.io = Some(IoTaskPool::get().spawn(async move { io::write(&paths, mutation, expected) }));
    Ok(())
}

fn near_color(left: [f32; 4], right: [f32; 4]) -> bool {
    left.into_iter()
        .zip(right)
        .all(|(left, right)| (left - right).abs() < 0.00001)
}

fn observe_events(world: &World, state: &mut Fixture) -> Result<(), String> {
    if let Some(messages) = world.get_resource::<Messages<AssetEvent<Gltf>>>() {
        for (index, event) in state.gltf_events.read(messages).enumerate() {
            if index >= 8192 {
                return Err("有限GLTF热更通知超出8192条预算".into());
            }
            if let AssetEvent::Modified { id } = event {
                if state
                    .animation_handle
                    .as_ref()
                    .is_some_and(|handle| handle.id() == *id)
                {
                    state.events.animation += 1;
                }
                if state
                    .model_handle
                    .as_ref()
                    .is_some_and(|handle| handle.id() == *id)
                {
                    state.events.gltf += 1;
                }
            }
        }
    }
    macro_rules! count {
        ($cursor:ident,$handle:ident,$field:ident,$ty:ty) => {
            if let Some(messages) = world.get_resource::<Messages<AssetEvent<$ty>>>() {
                for (index, event) in state.$cursor.read(messages).enumerate() {
                    if index >= 8192 {
                        return Err("有限资产热更通知超出8192条预算".into());
                    }
                    if let AssetEvent::Modified { id } = event {
                        if state
                            .$handle
                            .as_ref()
                            .is_some_and(|handle| handle.id() == *id)
                        {
                            state.events.$field += 1;
                        }
                    }
                }
            }
        };
    }
    count!(mesh_events, mesh_handle, mesh, Mesh);
    count!(material_events, material_handle, material, StandardMaterial);
    count!(image_events, image_handle, image, Image);
    Ok(())
}
