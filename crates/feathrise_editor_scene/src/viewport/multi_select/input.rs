//! 选择模式区分短点击和拖框；松手后固定预算捕获作者原点，完整选集才发布。

use super::{
    capture::SelectionDocument,
    resources::{PlacementSelectionSet, SelectedMember, SelectionGesture, SelectionRefresh, SelectionScan, SelectionSource},
};
use crate::authoring::EditorAuthoringSession;
use crate::authoring::placement_pose::{is_automatic_volume, placement_record_world_position};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::{
    asset_preview::gltf_tree::{TreeInput, ViewportRows},
    gltf_browser::{EditorGltfBrowserState, TreeReveal}, sidebars::SceneEditorSidebarState,
};
use crate::ui::scene_objects::{SceneObjectState, effective_metadata};
use crate::viewport::placement_move::{MoveInputContext, PlacementMoveState};
use crate::viewport::{
    LayerCandidateState, LayerTarget, components::ViewportHost,
    modes::{SelectionFilter, ViewportModeState},
};
use bevy::prelude::*;

pub(crate) fn box_filter(host: ViewportHost, filter: SelectionFilter) -> bool {
    // 类别筛选器只属于场景。切到文件后不能受上个标签中不可见的水体、植被等筛选影响。
    host == ViewportHost::Asset || matches!(filter, SelectionFilter::All | SelectionFilter::Placements)
}

pub(crate) fn handle_multi_select_pointer(
    mut selection: ResMut<PlacementSelectionSet>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    pointer: feathrise_editor_ui::CanvasPointer,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    modes: Res<ViewportModeState>,
    context: MoveInputContext,
    move_state: Res<PlacementMoveState>,
    document: SelectionDocument,
) {
    let mouse = &pointer.buttons;
    selection.click = None;
    if !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        && !mouse.any_just_released([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
    {
        selection.owns_mouse = false;
    }
    let interrupted = !pointer.primary_active();
    let escaped = keyboard.just_pressed(KeyCode::Escape);
    if selection.gesture.is_none() && (!mouse.just_pressed(MouseButton::Left)
        || guard.blocked() || context.pointer_over_ui() || escaped || interrupted) { return; }
    let sample = document.frame(&editor, &session, &modes, &context)
        .filter(|_| !move_state.owns_mouse());
    let (mut gesture, frame) = if let Some(gesture) = selection.gesture.take() {
        let Some((_, frame)) = sample.filter(|(source, frame)| !escaped && !interrupted && gesture.matches(source, frame, modes.filter))
        else {
            selection.owns_mouse = true;
            keyboard.clear();
            return; // 切换标签、换代、相机变化或和弦均取消整次手势，不补发单击。
        };
        (gesture, frame)
    } else {
        let Some((source, frame)) = sample else { return; };
        let Some(start) = pointer.start(frame.hovered, frame.cursor) else { return; };
        selection.scan = None;
        (SelectionGesture {
            source, camera: frame.camera, camera_entity: frame.camera_entity,
            filter: modes.filter, start, current: start,
            additive: keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
            dragging: false,
        }, frame)
    };
    if let Some(point) = pointer.position(frame.cursor) {
        gesture.current = point.clamp(Vec2::splat(-0.5), Vec2::splat(0.5));
    }
    let delta = (gesture.current - gesture.start) * gesture.camera.size * gesture.camera.inverse_scale;
    if delta.length_squared() > 16.0 {
        gesture.dragging = true;
        selection.owns_mouse = true;
    }
    if gesture.dragging { keyboard.clear(); }
    // 一帧内按下并松开的短点击也走同一次正式拾取，不留下永远等不到松手的手势。
    if !mouse.just_released(MouseButton::Left) {
        selection.gesture = Some(gesture);
    } else if gesture.dragging {
        selection.scan = Some(SelectionScan { gesture, cursor: 0, members: Vec::new(), rows: Vec::new() });
        editor.status = "正在框选对象…".into();
    } else {
        selection.click = Some(gesture);
    }
}

/// 多选时收起单物体属性，避免只操作其中一项；单项选择仍走原完整实例链。
pub(crate) fn publish_primary(
    selection: &PlacementSelectionSet,
    browser: &mut EditorGltfBrowserState,
    candidates: &mut LayerCandidateState,
) {
    if let [member] = selection.members.as_slice() {
        browser.select_primitive_placement_from_viewport(member.id.clone());
    } else {
        browser.clear_viewport_selection();
    }
    candidates.selected = selection
        .members
        .last()
        .map(|member| LayerTarget::Placement(member.id.clone()));
    candidates.selected_author_index = selection.members.last().map(|member| member.index);
    candidates.hover = None;
    candidates.hover_author_index = None;
    candidates.clear_objects = false;
}

pub(crate) fn advance_multi_selection(
    mut selection: ResMut<PlacementSelectionSet>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    modes: Res<ViewportModeState>,
    mut ui: ParamSet<(
        (MoveInputContext, SelectionDocument),
        (ResMut<EditorGltfBrowserState>, ResMut<LayerCandidateState>),
        (TreeInput, Option<ResMut<SceneEditorSidebarState>>, Option<ResMut<TreeReveal>>),
    )>,
    move_state: Res<PlacementMoveState>,
    standalone: Option<Res<crate::standalone::StandaloneEditorMode>>,
    objects: Option<Res<SceneObjectState>>,
) {
    let host = ui.p0().1.pointer.document_host();
    if selection.box_busy() && host == Some(ViewportHost::Scene) {
        ui.p1().1.freeze_selection(); // 淘汰未完成的场景候选，保留旧选集直到框选完整采用。
    }
    if let Some(mut scan) = selection.scan.take() {
        let (context, document) = ui.p0();
        if move_state.owns_mouse() || !document.frame(&editor, &session, &modes, &context)
            .is_some_and(|(source, frame)| scan.gesture.matches(&source, &frame, modes.filter)) { return; }
        match document.capture(&mut scan, &session, objects.as_deref()) {
            Err(error) => { editor.status = error; return; }
            Ok(false) => { selection.scan = Some(scan); return; }
            Ok(true) => {}
        }
        if let SelectionSource::Model(source) = scan.gesture.source {
            let (mut tree, sidebar, mut reveal) = ui.p2();
            let Some(mut sidebar) = sidebar else { return; };
            editor.status = format!("已选择{}个对象", scan.rows.len());
            tree.select_viewport(source.revision, ViewportRows::Box { rows: scan.rows, additive: scan.gesture.additive },
                &mut editor, &mut sidebar, reveal.as_deref_mut());
        } else {
            let (mut browser, mut candidates) = ui.p1();
            if scan.gesture.additive && !selection.members.is_empty() && !selection.ready_for(&session) {
                editor.status = "多选对象位置正在更新，请稍后再追加框选".into();
                return;
            }
            let mut members = if scan.gesture.additive {
                selection.viewport_members(&session, objects.as_deref())
            } else {
                Vec::new()
            };
            for member in scan.members {
                if !members.iter().any(|old| old.id == member.id) { members.push(member); }
            }
            if members.len() > super::MAX_SELECTED {
                editor.status = "追加框选超过多选上限，原选择已保留".into();
                return;
            }
            selection.publish(members, &session);
            publish_primary(&selection, &mut browser, &mut candidates);
            let primary = candidates.selected.clone();
            if let Some(scene_id) = selection.scene_id.as_ref() {
                candidates.record_viewport_tree_selection(scene_id, None, primary, None);
            }
            editor.status = format!("已选择{}个普通资产；切到移动模式可整组拖动", selection.members.len());
        }
        return;
    }
    // 场景摆放和当前文件树各自保留自己的选集，文件画布不能触发场景的清空或刷新。
    if host == Some(ViewportHost::Asset) { return; }
    let (mut browser, mut candidates) = ui.p1();
    let hidden_for_play = !editor.open
        && standalone.as_ref().is_some_and(|mode| mode.embedded_playing());
    let Some(draft) = session
        .draft
        .as_ref()
        .filter(|draft| (editor.open || hidden_for_play)
            && editor.selected_scene_id.as_ref() == Some(&draft.scene_id))
    else {
        selection.clear();
        selection.gesture = None;
        selection.scan = None;
        selection.scene_id = None;
        return;
    };
    if selection
        .scene_id
        .as_ref()
        .is_some_and(|map| map != &draft.scene_id)
    {
        selection.clear();
        selection.scan = None;
        selection.scene_id = Some(draft.scene_id.clone());
    }
    if hidden_for_play {
        // 常驻试玩只收起作者呈现：保留同图完整选集，不用隐藏期间的输入/面板重解释选择。
        // 真正关闭或场景身份失效仍经过上方原清理入口，返回后继续原有有界身份复核。
        return;
    }
    if !modes.mode.transforms_placement() && !move_state.owns_mouse() && !selection.box_busy() {
        if let Some(id) = browser
            .selected_placement_id
            .as_ref()
            .filter(|_| !browser.selected_file_item() || browser.transform_placement_id().is_some())
        {
            if let Some((index, record)) = browser
                .placement_record_index(id, session.placement_structure_revision)
                .and_then(|index| {
                    draft
                        .placements
                        .placements
                        .get(index)
                        .map(|record| (index, record))
                })
                .filter(|(_, record)| record.id == *id
                    && effective_metadata(objects.as_deref(), &session, record).selectable())
            {
                if record.building_preset_id.is_some() || is_automatic_volume(record) {
                    if !selection.members.is_empty() || selection.ready || selection.refresh.is_some() {
                        selection.clear();
                    } // 同ID主项也重验作者归属；空闲帧不重复分配空集或发布Changed。
                } else if selection.members.len() != 1 || selection.members[0].id != *id {
                    let position = match placement_record_world_position(draft, record) {
                        Ok(position) => position,
                        Err(error) => {
                            selection.clear();
                            publish_primary(&selection, &mut browser, &mut candidates);
                            editor.status = error;
                            return; // 源失效时撤销整项编辑资格，不能以局部点重新激活旧主选择。
                        }
                    };
                    selection.publish(
                        vec![SelectedMember {
                            id: id.clone(),
                            index,
                            position,
                        }],
                        &session,
                    );
                }
            }
        } else if browser.selected_file_item() || (browser.selected_placement_id.is_none() && candidates
                .selected
                .as_ref()
                .is_some_and(|target| !matches!(target, LayerTarget::Placement(_))))
        {
            if !selection.members.is_empty() || selection.ready || selection.refresh.is_some() {
                selection.clear(); // 文件子行只保留所属实例，不能借 Shift 追加把它升为整件摆放。
            }
        }
    }
    if move_state.owns_mouse() || selection.members.is_empty() || selection.ready_for(&session) {
        return;
    }
    let restart = selection.refresh.as_ref().is_none_or(|refresh| {
        refresh.revision != session.revision
            || refresh.structure != session.placement_structure_revision
            || refresh.terrain != session.terrain_revision
            || refresh.derived_pose != session.placement_derived_pose_revision
    });
    if restart {
        selection.ready = false;
        selection.refresh = Some(SelectionRefresh {
            revision: session.revision,
            structure: session.placement_structure_revision,
            terrain: session.terrain_revision,
            derived_pose: session.placement_derived_pose_revision,
            cursor: 0,
            members: Vec::new(),
        });
    }
    let mut refresh = selection.refresh.take().expect("已建立局部复核");
    if !browser.placement_index_ready(session.placement_structure_revision) {
        selection.refresh = Some(refresh);
        return; // 索引未完整采用时不推进或重复复制局部批次。
    }
    let end = (refresh.cursor + super::REFRESH_BUDGET).min(selection.members.len());
    for member in &selection.members[refresh.cursor..end] {
        let Some(index) =
            browser.placement_record_index(&member.id, session.placement_structure_revision)
        else {
            continue;
        };
        if let Some(record) = draft
            .placements
            .placements
            .get(index)
            .filter(|record| record.id == member.id
                && (selection.is_tree_selection() || effective_metadata(objects.as_deref(), &session, record).selectable())
                && record.building_preset_id.is_none() && !is_automatic_volume(record))
        {
            let position = match placement_record_world_position(draft, record) {
                Ok(position) => position,
                Err(error) => { editor.status = error; continue; }
            };
            refresh.members.push(SelectedMember {
                id: member.id.clone(),
                index,
                position,
            });
        }
    }
    refresh.cursor = end;
    if end == selection.members.len() {
        selection.republish(refresh.members, &session, objects.as_deref());
        // 结构历史可能把多选缩为单项；恢复其完整实例目标，但同ID已选子网格仍保留精确身份。
        let primary_matches = selection.members.len() == 1
            && browser.selected_placement_id.as_deref() == Some(selection.members[0].id.as_str());
        if !primary_matches {
            publish_primary(&selection, &mut browser, &mut candidates);
        }
    } else {
        selection.refresh = Some(refresh);
    }
}
