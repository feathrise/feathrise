//! 内容行和工作区页签共用编辑器按钮的实际指针位置，松开到另一个 GLB 才交给原编辑命令。

use super::*;
use feathrise_editor_animation_model::request::{GlbContentDropTarget, checked_clip_path};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, drop_onto_file.in_set(feathrise_editor_animation_model::host::GlbDragInput).before(SceneEditorSystemSet::Input));
}

fn drop_onto_file(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut panel: ResMut<State>,
    mut state: ResMut<AnimationEditorState>,
    selection: Res<GlbTreeSelection>,
    rows: Query<(&GlbTreeRow, &RelativeCursorPosition, &InheritedVisibility, &ComputedNode)>,
    buttons: Query<(
        &Button,
        &RelativeCursorPosition,
        &InheritedVisibility,
        &ComputedNode,
    )>,
    mut tabs: Query<(
        &GlbContentDropTarget,
        &RelativeCursorPosition,
        &InheritedVisibility,
        &mut EditorButtonClick,
    )>,
) {
    let Some(mouse) = mouse.as_deref() else {
        return;
    };
    let hovered_slot = || buttons.iter().find_map(|(b, c, v, n)| match b {
        Button::Slot(row) if c.cursor_over() && v.get() && !n.is_empty() => Some(*row), _ => None,
    });
    let host = &context.host;
    if !context.window_accepts_input() || context.guard.blocked() || !host.open || host.closing
        || host.switching_scene || host.weights_own_viewport || host.geometry_owns_viewport
        || host.project_identity != panel.project || panel.root != host.asset_root
        || context.cancel_requested(keys.as_deref()) || state.ready_import.is_some() || panel.review.is_some()
    {
        if panel.drag.is_some() || panel.pending_drop.is_some() {
            panel.drag = None;
            panel.pending_drop = None;
            panel.slot_hover = None;
            panel.drop_hint = None;
        }
        return;
    }
    if mouse.just_pressed(MouseButton::Left) {
        if panel.pending_drop.is_some() { panel.pending_drop = None; }
        if state.busy() || !context.available(&preview, &media) { return; }
        let Some((row, _, _, _)) = rows.iter().find(|(r,c,v,n)|
            c.cursor_over() && v.get() && !n.is_empty() && panel.path.as_deref() == Some(r.path.as_path())) else { return; };
        panel.drag = state.can_freeze_transfer(&row.path).then(|| panel.freeze_row(&selection, row)).flatten();
    }
    let Some(source) = panel.drag.as_ref() else { return; };
    let material = source.kind() == ContentKind::Material;
    // 侧栏的同文件材质替换不需要独立标签，跨文件操作始终要求实际按下的来源标签继续存活。
    if !(source.live(&state, &media) || material && source.tab.is_none()
        && panel.shown.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &source.document)))
        || !mouse.pressed(MouseButton::Left) && !mouse.just_released(MouseButton::Left)
    {
        panel.drag = None;
        panel.slot_hover = None;
        return;
    }
    let tab = tabs.iter_mut().find(|(_, cursor, visibility, _)| cursor.cursor_over() && visibility.get());
    let destination = tab.and_then(|(tab, _, _, mut click)| {
        let path = checked_clip_path(&source.root, &tab.0).ok()?;
        if path == source.origin || source.tab.is_none()
            || !media.tabs().any(|entry| entry.id == tab.1 && entry.path == tab.0)
        {
            return None;
        }
        if media.expanded.as_ref().is_none_or(|entry| entry.id != tab.1) && !state.busy() {
            *click = EditorButtonClick::triggered();
        }
        Some((tab.1, path))
    }).or_else(|| {
        let tab = media.expanded.as_ref()?;
        if material || host.glb_drop_hover != Some(tab.id) || source.tab == Some(tab.id)
            || preview.selected_tab != Some(tab.id) || !media.active(host.tab) { return None; }
        let path = checked_clip_path(&source.root, &tab.path).ok()?;
        (path != source.origin).then_some((tab.id,path))
    });
    let hint = destination.as_ref().filter(|_| !material)
        .and_then(|(_, path)| path.strip_prefix(&host.asset_root).ok()).map(|p| p.display().to_string());
    if panel.drop_hint != hint { panel.drop_hint = hint; }
    if !mouse.just_released(MouseButton::Left) {
        if material {
            let hit = hovered_slot();
            if hit != panel.slot_hover { panel.slot_hover = hit; }
        }
        return;
    }
    let source = panel.drag.take().unwrap();
    panel.slot_hover = None;
    if material {
        if panel.slots_open && !state.busy() && context.available(&preview, &media)
            && let Some(slot) = hovered_slot()
        {
            if panel.shown.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &source.document)) {
                material::drop_material(&mut panel, &mut state, source.spans[0].first, slot);
            }
            // 跨文件材质落点由 P1 的 material::drop_external 接管，松到页签不改槽。
        }
        return;
    }
    let Some((tab, path)) = destination else { return; };
    panel.show_feedback = true;
    // 只允许目标自己的切签复验完成后继续本次手势。普通忙碌时不排队，不向第三个标签转交。
    let loading = state.work.as_ref().is_some_and(|work| work.path == path)
        && state.sessions.get(&path).is_some_and(|session| session.source_changed);
    if state.busy() && !loading || !media.active(host.tab) {
        state.status = "请先完成当前 GLB 操作".into();
    } else if let Some(session) = state.sessions.get(&path) {
        panel.drop_entered = media.expanded.as_ref().is_some_and(|entry| entry.id == tab);
        panel.pending_drop = Some((TransferFile::capture(tab, &path, session), source));
        state.status = "正在核对目标 GLB".into();
    } else {
        state.status = "请等待目标 GLB 加载后再拖入".into();
    }
    state.changed();
}
