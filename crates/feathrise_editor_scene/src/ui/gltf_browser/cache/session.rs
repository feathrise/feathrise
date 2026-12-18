//! GLB浏览器会话关闭、退役推进与各有界状态机的Update编排。

use bevy::prelude::*; // Res、ResMut和Assets系统参数。
use bevy::world_serialization::WorldAsset; // 浏览器只读Scene0原始World。

use super::super::EditorGltfBrowserState; // 活动会话与退役队列共用唯一资源。
use super::super::entries::{advance_visible_entries_build, request_visible_entries_rebuild}; // 完整树分帧构建与请求。
use super::super::retirement::take_browser_session_generation; // 关闭只移动所有权到预留退役槽。
use super::signature_sync::synchronize_signature_build; // 摆放结构签名按固定记录预算推进。
use super::{
    collect_invalidated_paths, invalidate_cached_paths, process_asset_demand_budget,
    process_loading_budget,
}; // 资产事件、需求和Scene0读取均由父模块提供有界步骤。
use crate::authoring::EditorAuthoringSession; // 草稿摆放表只由分帧签名任务读取。
use crate::resources::SceneEditorState; // F12关闭时立即撤下公开浏览状态。

/// 当前资源是否仍拥有需要从公开会话撤下的活动数据。
fn has_live_browser_session(state: &EditorGltfBrowserState) -> bool {
    state.initialized
        || state.signature_build.is_some()
        || state.entries_build.is_some()
        || !state.assets.is_empty()
        || !state.entries.is_empty()
        || !state.signature.is_empty()
        || !state.expanded_placements.is_empty()
        || !state.expanded_groups.is_empty()
        || state.selection_validation_path.is_some()
        || state.selection.is_some()
        || state.selected_main_row.is_some()
        || state.selected_group.is_some()
        || state.selected_placement_id.is_some()
        || !state.loading_queue.is_empty()
        || !state.status.is_empty() // 关闭等待提示也属于当前公开会话。
}

/// F12关闭同帧清空公开行、选择和活动索引，大型所有权随后按固定预算释放。
pub(super) fn release_browser_session(state: &mut EditorGltfBrowserState) {
    let generation = take_browser_session_generation(state); // 所有容器只做mem::take/移动。
    state.retirement.enqueue_close(generation); // 第二代槽专门保证关闭不会被正常换代阻塞。
}

/// 使用已发布的摆放索引，精确选择最多增减两个路径，继续走原分帧加载与退役。
fn sync_selection_validation_demand(session: &EditorAuthoringSession, state: &mut EditorGltfBrowserState) {
    let scene = session.draft.as_ref().map(|draft| draft.scene_id.as_str());
    let same_scene = scene.is_some() && scene == state.observation.draft_scene_id.as_deref();
    if same_scene && !state.placement_index_ready(session.placement_structure_revision) { return; }
    let instance = state.picked_file.as_ref().and_then(|row| row.instance.as_ref())
        .or_else(|| state.selection.as_ref().map(|selection| &selection.placement_id));
    let path = instance.filter(|_| same_scene).and_then(|instance| {
        let index = state.placement_record_indices.get(instance)?;
        let placement = state.signature.get(*index)?;
        placement.asset_target.is_scene0().then_some(&placement.asset_path)
    });
    if path == state.selection_validation_path.as_ref() { return; }
    let next = path.cloned();
    if let Some(previous) = std::mem::replace(&mut state.selection_validation_path, next.clone()) {
        state.asset_demand_changes.insert(previous);
    }
    if let Some(path) = next { state.asset_demand_changes.insert(path); }
}

/// 文件换代时同时核对公共属性、网格绑定及视口归属，失踪的只读行不能回退成一次摆放点击。
pub(super) fn reload_file_selection(state: &mut EditorGltfBrowserState, released_source_pick: bool) -> bool {
    let Some(old) = state.picked_file.as_ref().filter(|row| !row.current(state)) else { return false };
    let next = old.reloaded(state, released_source_pick);
    if let Some(row) = &next {
        state.selection = row.mesh_selection(row.instance.as_ref().is_some_and(|id| state.duplicate_placement_ids.contains(id)));
    } else {
        state.selected_placement_id = None;
        state.selection = state.selection.take().and_then(|mesh| {
            let placement = state.signature.get(*state.placement_record_indices.get(&mesh.placement_id)?)?;
            if !placement.owns_water_binding(&mesh) { return None; }
            super::super::helpers::revalidate_selection(state, mesh, &state.duplicate_placement_ids)
        });
    }
    // 打开预览会把磁盘目录换成动画草稿。仅续接 reloaded 已核对文件、编号和原名的选中片段，
    // 更新磁盘/草稿编号的解释，保留原场景版本和实例约束，供属性按钮核对和关闭后重开。
    state.clip_target = state.selected_tree_clip().and_then(|target| {
        let row = next.as_ref()?;
        let (current, _) = row.file.index.source_clip(row.raw)?;
        let mut target = target.clone();
        if let crate::ui::scene_context_menu::SceneObjectKey::SourceGlbAnimation { clip, .. } = &mut target.key {
            *clip = current;
        }
        Some(target)
    });
    state.picked_file = next;
    true
}

/// 草稿结构、展开需求、相关Scene0事件或有界加载队列驱动浏览缓存更新。
pub(crate) fn refresh_gltf_browser_cache(
    session: Res<EditorAuthoringSession>, // 数值拖动Changed只做O(1)观察。
    editor: Res<SceneEditorState>,          // F12关闭时立即撤下浏览公开状态。
    standalone: Option<Res<crate::standalone::StandaloneEditorMode>>,
    asset_server: Res<AssetServer>,       // 建立强Scene0句柄并解析Mesh子资产标签。
    mut scene_events: feathrise_scene_core::residency::ResidentAssetEventReader<WorldAsset>, // 热更事件按固定预算消费。
    mut state: ResMut<EditorGltfBrowserState>, // 活动树与最多两代退役数据。
    objects: Option<Res<crate::ui::scene_objects::SceneObjectState>>,
    sidebar: Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>,
    animation: Option<Res<crate::ui::asset_preview::AnimationEditorState>>,
    documents: Option<Res<crate::ui::asset_preview::DocumentState>>,
    mut selection: Option<ResMut<feathrise_editor_animation_model::request::GlbTreeSelection>>,
    mut commands: Commands,
) {
    state.retirement.advance_frame(); // 无论F12开关状态，每帧只推进一次固定析构预算。
    state.retirement.flush(&mut commands);

    // 嵌入试玩只隐藏作者呈现，仍属于同一作者会话；选择、展开和稳定索引不得因此退役。
    // 隐藏期间仍按原固定预算维护热更/签名，真正关闭或退出场景继续走原退役路径。
    if !editor.open && !standalone.as_ref().is_some_and(|mode| mode.embedded_playing()) {
        scene_events.clear(); // 关闭态不积累下一会话的旧资产事件游标。
        if has_live_browser_session(&state) {
            release_browser_session(&mut state); // 对外状态同帧为空，大容器进入预留关闭槽。
        }
        super::file::poll(&mut state, animation.as_deref());
        return;
    }

    if !state.initialized && !state.retirement.is_empty() {
        scene_events.clear();
        if state.status != "场景树：正在分帧释放上次会话，完成后自动重新打开"
        {
            state.status = "场景树：正在分帧释放上次会话，完成后自动重新打开".to_owned();
        }
        return; // 上次关闭尚未清完时不启动新会话，反复开关也不会生成第三退役代。
    }

    let previous = state.picked_file.as_ref().map(|row| row.file.clone());
    // 先用旧目录确认选中的是对象本身。首次建模及其撤销会切换虚拟创建行与真实节点，
    // 旧行号不能继承，仍选中同一摆放。只读子行和其他对象继续按原目录规则重新核验。
    let source_edits = session.draft.as_ref().map(|draft| &draft.source_glb_edits);
    let source_changed = source_edits.map_or(!state.source_glb_edits.0.is_empty(), |edits|
        state.source_glb_edits.verify_current(edits).is_err());
    if source_changed && previous.is_some() && let Some(draft) = &session.draft
        && state.observation.draft_scene_id.as_deref() == Some(draft.scene_id.as_str())
        && let Some(id) = state.transform_placement_id()
        && [
            draft.source_glb_edits.surface_change_since(&state.source_glb_edits),
            state.source_glb_edits.surface_change_since(&draft.source_glb_edits),
        ].into_iter().flatten().any(|change| {
            change.before.id == id && change.after.id == id
                && change.before.asset_target.is_builtin_mesh() && !change.after.asset_target.is_builtin_mesh()
                && draft.placements.placements.get(change.index).is_some_and(|r| r == &change.before || r == &change.after)
        })
    {
        let id = id.to_owned();
        state.select_primitive_placement_from_viewport(id);
    }
    let invalidated = collect_invalidated_paths(&mut scene_events, &mut state);
    let mut entries_changed = invalidate_cached_paths(&mut state, invalidated);
    if let Some(sidebar) = sidebar && state.compact_tree != sidebar.scene_tree.compact {
        state.compact_tree = sidebar.scene_tree.compact;
        entries_changed = true;
    }
    if let Some(draft) = session.draft.as_ref()
        && state.observation.draft_scene_id.as_deref() == Some(draft.scene_id.as_str())
        && state.set_main_file(draft.motion.main_file())
    {
        if let Some(path) = state.main_glb_path.clone().filter(|path| state.assets.contains_key(path)) {
            invalidate_cached_paths(&mut state, std::collections::BTreeSet::from([path]));
        }
        entries_changed = true; // 仅更新主 GLB 内容的保存不会改变摆放签名。
    }
    let mut released_source_pick = false;
    if source_changed {
        let previous = std::mem::replace(&mut state.source_glb_edits, source_edits.cloned().unwrap_or_default());
        released_source_pick = state.picked_file.as_ref().is_some_and(|row| row.instance.as_ref()
            .and_then(|id| state.placement_asset_paths.get(id)).and_then(|path| previous.version(path))
            .is_some_and(|version| std::sync::Arc::ptr_eq(&version.file, &row.file)));
        if !previous.0.is_empty() { state.retirement.retire(previous); }
        entries_changed = true; // 未保存节点层级与文件更改原子显示。
    }
    sync_selection_validation_demand(&session, &mut state);
    entries_changed |= process_asset_demand_budget(&mut state, &asset_server);
    let root = documents.as_ref().map(|doc| doc.asset_root()).filter(|path| !path.as_os_str().is_empty())
        .map(std::borrow::Cow::Borrowed).unwrap_or_else(|| std::borrow::Cow::Owned(crate::authoring::workspace_asset_root()));
    if let Some(path) = state.standalone_path.as_ref()
        && let Some(cached) = state.assets.get(path)
        && cached.phase != super::CachedGltfAssetPhase::Loading
        && !cached.draft_matches(animation.as_ref().and_then(|state| state.sessions.get(&root.join(path))).map(|s| &s.document))
    {
        let invalidated = std::collections::BTreeSet::from([path.clone()]);
        entries_changed |= invalidate_cached_paths(&mut state, invalidated);
    }
    entries_changed |= process_loading_budget(&mut state, animation.as_deref(), &root);
    if entries_changed {
        request_visible_entries_rebuild(&mut state); // 同一Update只递增一次行修订。
    }
    synchronize_signature_build(&session, session.is_changed(), &mut state, objects.as_deref()); // 完成时会自行请求新结构行树。
    advance_visible_entries_build(&mut state); // 稳定时O(1)，在途时受操作、行、路径和字符四重预算。
    if reload_file_selection(&mut state, released_source_pick) && !state.outside_scene_tab
        && let Some(row) = &state.picked_file
        && let Some(pick) = selection.as_mut().filter(|pick| pick.path.as_ref() == Some(&row.file.path))
    {
        if row.builtin.is_some() {
            // 选择随摆放交接，目录编号和源操作只在真实 GLB 采用后更新。
            pick.item = row.content_item();
            pick.properties = row.properties(&state);
            pick.revision = pick.revision.wrapping_add(1);
        } else { row.file.index.refresh_properties(Some(row.raw), pick); }
    }
    if state.picked_file.is_none() && !state.outside_scene_tab && let Some(file) = &previous
        && let Some(selection) = selection.as_mut().filter(|selection| selection.path.as_ref() == Some(&file.path))
    {
        selection.clear(); // 文件已换代，不把旧行号的属性或打开按钮留给同位置的新对象。
    }
    if let Some(previous) = previous { state.retirement.release_file(previous); }
}
