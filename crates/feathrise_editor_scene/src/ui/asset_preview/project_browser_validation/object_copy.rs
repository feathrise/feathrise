//! 验收只产生原文件打开消息及窗口指针、键盘事件，观察真实标签、草稿、视口与文件回执。
use super::*;
use super::super::types::AssetPreviewCanvas;
use crate::{standalone::{glb_tree_validation, validation_fixture::ui_visible}, ui::file_manager::OpenManagedFile};
use bevy::camera::visibility::ViewVisibility;
use feathrise_editor_animation_model::{
    assembly::AnimationTimelineClose,
    data::{ContentItem, ContentKind},
    request::{GlbContentDropTarget, GlbTreeSelection},
    resources::{Edit, Session, StructureOrigin},
};

const SOURCE: &str = "长剑与剑鞘.glb";
const EMPTY: &str = "空白.glb";
const TARGET: &str = "侠客.glb";
const PARTS: [&str; 2] = ["长剑", "剑鞘"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Begin, Empty, Tree, Sword, CopyOne, OpenEmpty, RejectPaste, Rejected, Sheath, Selected,
    Copy, Drag, Dragged, EmptyUndo, EmptyReset, Actor, Paste, Pasted, Undo, Undone, Redo, Redone,
    Pick(usize), Picked(usize), SelectClip, OpenClip, Play, FirstMotion, Moving, SeekEnd, EndPose, Close,
    Save, Saved, Reopen, CheckReopen,
}

pub(super) fn open(world:&mut World, run:&Run, file:&str) {
    world.write_message(OpenManagedFile {path:run.assets.join(file)});
}

pub(super) fn active<'a>(world:&'a World, run:&Run, file:&str) -> Option<&'a Session> {
    let tab = author::active_file(world, file)?;
    let state = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    let session = state.current()?;
    (!state.busy() && !session.source_changed && state.author_path()==Some(run.assets.join(file).as_path())
        && preview.selected_tab==Some(tab) && preview.selected_path.as_deref()==Some(file)).then_some(session)
}

pub(super) fn control(world:&mut World, window:Entity, state:ButtonState) {
    window_event(world, KeyboardInput { window, state, key_code:KeyCode::ControlLeft,
        logical_key:Key::Control, repeat:false, text:None });
}

/// 用当前会话已采用的字节做后台摘要。轮询时重验保存请求，避免旧版本回执混入新文件。
pub(super) fn adopted_digest(run: &mut Run, session: &Session) -> Result<Option<(u64, String)>, String> {
    let (id, bytes) = session.adopted_disk_save().ok_or("缺少当前文档采用的保存版本")?;
    let task = run.object_digest.get_or_insert_with(|| {
        let bytes = bytes.clone();
        bevy::tasks::AsyncComputeTaskPool::get().spawn(async move { (id, evidence::sha256(&bytes)) })
    });
    let Some((request, digest)) = check_ready(task) else { return Ok(None); };
    run.object_digest = None;
    if request != id { return Err("核对摘要时保存请求已变化".into()); }
    Ok(Some((request, digest)))
}

fn parts(session: &Session) -> Option<[usize; 2]> {
    let node = |name: &str| session.document.nodes.iter().position(|n| n.name == name);
    Some([node(PARTS[0])?, node(PARTS[1])?])
}

fn shown(world:&mut World, run:&Run, file:&str, after_save:bool) -> Result<bool,String> {
    if !gltf_tree::validation_tree_settled(world, &run.assets.join(file)) { return Ok(false); }
    let Some(session) = active(world, run, file) else { return Ok(false); };
    let doc = &session.document;
    let Some([sword, sheath]) = parts(session) else { return Ok(false); };
    let preview = world.resource::<AssetPreviewState>();
    let Some(model) = preview.model.as_ref().filter(|_| preview.displayed_model_document(doc).is_some())
        else { return Ok(false); };
    if [sword,sheath].iter().any(|id|model.scene_nodes.get(id).is_none_or(|n|
        n.local_bounds.is_none() || world.get::<GlobalTransform>(n.entity).is_none())) { return Ok(false); }
    if model.scene_nodes[&sword].entity == model.scene_nodes[&sheath].entity {
        return Err("共享网格的长剑和剑鞘错误地共用一个实例".into());
    }
    let row = usize::from(file==TARGET);
    if doc.clips.get(row).is_none_or(|clip|clip.name!="拔剑" || clip.events.len()!=1
        || !clip.channels.iter().any(|c|c.node==sword && c.sample(1.)==[0.45,0.9,0.]))
        || session.metadata.channel_trees.len()!=row+1 || session.metadata.durations.get(row)!=Some(&1.)
        || session.metadata.event_order[row].len()!=1 || !session.metadata.channels_by_node[row].contains_key(&sheath)
    { return Err("角色预览的新增动作、事件或轨道树未随结构发布".into()); }
    if after_save {
        if session.dirty() || session.cursor!=0 { return Err("重开不应继承会话历史".into()); }
    } else if !session.dirty() || session.cursor!=1
        || !matches!(session.history.as_slice(), [Edit::Structure {origin:StructureOrigin::ObjectImport,..}])
    { return Err("多选模型没有合成一笔完整结构历史".into()); }
    Ok(true)
}

/// 目录与实体可能先于首帧材质就绪。武器与组合角色共用青色贴图，等实际画布显示后才收截图。
pub(super) fn capture_albedo(world: &mut World, run: &mut Run, name: &str) -> Result<bool, String> {
    let Some([min, max]) = visible(world, |_: &AssetPreviewCanvas| true)
        .and_then(|canvas| author::panel_pixels(world, canvas)) else { return Ok(false); };
    let rect = URect::from_corners(Vec2::from(min).as_uvec2(), Vec2::from(max).as_uvec2());
    capture_region(world, run, name, Some(evidence::Region::Weapons(rect)))
}

/// 只取原动画双缓冲当前显示的一侧。时间从已发布姿态读取，不能把领先一帧的播放头当作画面。
fn weapon_frame(world: &World, run: &Run) -> Option<(f32, [Vec3; 2])> {
    let session = active(world, run, TARGET)?;
    let (binding, front, pose, _) = embedded_frame(world, &run.assets, TARGET)?;
    if !session.timeline_open || session.clip != 1 || session.document.clips.get(1)?.name != "拔剑"
        || pose.rig.error.is_some() || pose.rig.mix || pose.draft.is_some() || !(0.0..=1.0).contains(&pose.time)
    { return None; }
    let mut positions = [Vec3::ZERO; 2];
    for (i, node) in parts(session)?.into_iter().enumerate() {
        let entity = binding.node(front, node)?;
        let displayed = world.get::<Transform>(entity)?;
        if !world.get::<InheritedVisibility>(entity)?.get()
            || !displayed.to_matrix().abs_diff_eq(pose.local.get(node)?.to_matrix(), 1e-5)
            || !world.get::<Children>(entity)?.iter().any(|child|
                world.get::<Mesh3d>(child).is_some() && world.get::<ViewVisibility>(child).is_some_and(|v| v.get()))
        { return None; }
        positions[i] = displayed.translation;
    }
    // 夹具两条线性位移方向相反，必须在同一帧分别落在各自的可见实体上。
    let t = pose.time;
    (positions[0].abs_diff_eq(Vec3::new(0.45, 0.2 + 0.7 * t, 0.0), 1e-5)
        && positions[1].abs_diff_eq(Vec3::new(0.61, 0.2 - 0.1 * t, 0.0), 1e-5)).then_some((t, positions))
}

pub(super) fn advance(world:&mut World, run:&mut Run, window:Entity, step:Step) -> Result<Option<Stage>,String> {
    use Step::*;
    let action = |world:&mut World, run:&mut Run, action| click(world,run,window,|btn:&SceneEditorActionButton|btn.0==action);
    let button = |world:&mut World, run:&mut Run, name:&str| {
        let entity = workflow_validation::composition_button(world,name);
        character::click_control(world,run,window,entity)
    };
    let item = |id| ContentItem {kind:ContentKind::Node,id};
    let next = match step {
        Begin | Reopen => {
            if !world.get_resource::<SceneEditorState>().is_some_and(|editor|editor.open && editor.pending_scene_transition.is_none())
                || !world.contains_resource::<FileManagerState>()
                || world.get_resource::<crate::workbench::WorkbenchModel>().is_some_and(|m|!m.visible || m.modal || m.busy)
            { return Ok(None); }
            if step==Reopen { open(world,run,TARGET); CheckReopen } else { open(world,run,EMPTY); Empty }
        }
        Empty => {
            let Some(empty) = active(world,run,EMPTY) else {return Ok(None);};
            if !empty.document.nodes.is_empty() || !empty.document.clips.is_empty() || empty.dirty() {
                return Err("空目标已经存在内容".into());
            }
            open(world,run,SOURCE);
            Tree
        }
        Tree => {
            if active(world,run,SOURCE).is_none() { return Ok(None); }
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible()
                && !click(world,run,window,|tab:&SceneEditorSidebarTabButton|
                    tab.0==EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)) { return Ok(None); }
            Sword
        }
        Sword => {
            if !glb_tree_validation::select_item(world,&mut run.object_pointer,item(0))? { return Ok(None); }
            if run.steps.contains_key("objects_rejected") {
                control(world,window,ButtonState::Pressed);
                Sheath
            } else { CopyOne }
        }
        // “拔剑”还驱动剑鞘。先走真实按钮拒绝半段动画，随后才选择完整一组重试。
        CopyOne => {
            if world.resource::<GlbTreeSelection>().single_item() != Some(item(0))
                || !button(world, run, "copy-objects") { return Ok(None); }
            OpenEmpty
        }
        OpenEmpty => {
            if !world.resource::<AnimationEditorState>().status.contains("已复制所选模型") { return Ok(None); }
            open(world, run, EMPTY);
            RejectPaste
        }
        RejectPaste => {
            if active(world, run, EMPTY).is_none() || !button(world, run, "paste-objects") { return Ok(None); }
            Rejected
        }
        Rejected => {
            let Some(empty) = active(world, run, EMPTY) else { return Ok(None); };
            let state = world.resource::<AnimationEditorState>();
            let source = state.sessions.get(&run.assets.join(SOURCE)).ok_or("拒绝时来源已丢失")?;
            if empty.dirty() || empty.cursor != 0 || !empty.history.is_empty()
                || !empty.document.nodes.is_empty() || !empty.document.clips.is_empty()
                || source.dirty() || !source.history.is_empty() || source.document.nodes.len() != 3
                || state.glb_publication_sequence != 0 {
                return Err("未完整选择拔剑动作时，草稿、历史或磁盘发布发生了变化".into());
            }
            if !state.status.contains("animations[0]") || !state.status.contains("nodes[1]") { return Ok(None); }
            run.steps.insert("objects_rejected".into(), json!({"reason":state.status,
                "target_cursor":empty.cursor,"source_cursor":source.cursor,"nodes":empty.document.nodes.len()}));
            open(world, run, SOURCE);
            Tree
        }
        Sheath => {
            if !glb_tree_validation::select_item(world,&mut run.object_pointer,item(1))? { return Ok(None); }
            control(world,window,ButtonState::Released);
            Selected
        }
        Selected => {
            let selection = world.resource::<GlbTreeSelection>();
            if selection.projecting { return Ok(None); }
            if !(0..2).all(|i|selection.contains(&run.assets.join(SOURCE),item(i))) {
                return Err("Ctrl 点击未选中长剑和剑鞘".into());
            }
            Copy
        }
        Copy => {
            if !button(world,run,"copy-objects") {return Ok(None);}
            Drag
        }
        Drag => {
            if run.object_drag.is_none() {
                if !world.resource::<AnimationEditorState>().status.contains("已复制所选模型") {return Ok(None);}
                let Some(row) = gltf_tree::validation_node_row(world,0) else {return Ok(None);};
                let Some(origin) = glb_tree_validation::caption_point(world,row) else {return Ok(None);};
                let Some(destination) = world.query::<(&GlbContentDropTarget,&UiGlobalTransform,&ComputedNode,&InheritedVisibility)>()
                    .iter(world).find_map(|(tab,t,n,v)|(tab.0==EMPTY && !n.is_empty() && v.get()).then_some(t.translation.as_dvec2()))
                    else {return Ok(None);};
                run.object_drag=Some((row,origin,destination,0));
            }
            if !crate::ui::file_manager_validation::drag(world,&mut run.object_drag,window,None,default()) {return Ok(None);}
            Dragged
        }
        Dragged | Pasted | Redone | CheckReopen => {
            let file = if step==Dragged {EMPTY} else {TARGET};
            if active(world,run,file).is_none() {return Ok(None);}
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                click(world,run,window,|tab:&SceneEditorSidebarTabButton|tab.0==EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                return Ok(None);
            }
            if !shown(world,run,file,step==CheckReopen)? {return Ok(None);}
            let session = active(world,run,file).unwrap();
            let cursor = session.cursor;
            if step==CheckReopen {
                run.steps.insert("objects_reopened".into(),json!(session.document.clips.iter().map(|c|&c.name).collect::<Vec<_>>()));
                if !capture_albedo(world,run,"objects-reopened.png")? {return Ok(None);}
                return Ok(Some(Stage::ObjectCopy(Pick(0))));
            }
            if step==Pasted { Undo } else if step==Dragged {
                run.steps.insert("objects_drag".into(),json!(cursor));
                if !capture_albedo(world,run,"objects-empty.png")? {return Ok(None);}
                EmptyUndo
            } else {
                run.steps.insert("objects_redo".into(),json!(cursor));
                if !capture_albedo(world,run,"objects-actor.png")? {return Ok(None);}
                Pick(0)
            }
        }
        EmptyUndo | Undo => {
            if !action(world,run,EditorAction::Undo) {return Ok(None);}
            if step==EmptyUndo {EmptyReset} else {Undone}
        }
        EmptyReset | Undone => {
            let file = if step==EmptyReset {EMPTY} else {TARGET};
            let Some(s)=active(world,run,file).filter(|s|s.cursor==0 && !s.dirty()) else {return Ok(None);};
            if s.history.len()!=1 || s.document.nodes.iter().any(|n|n.name=="长剑" || n.name=="剑鞘")
                || s.document.clips.len()!=usize::from(file==TARGET) {return Err("一次撤销未完整恢复目标".into());}
            if step==EmptyReset {open(world,run,TARGET); Actor} else {
                run.steps.insert("objects_undo".into(),json!(s.cursor));
                Redo
            }
        }
        Actor => {
            let Some(s)=active(world,run,TARGET) else {return Ok(None);};
            if s.document.clips.len()!=1 || s.document.clips[0].name!="夹具动作" {return Err("角色初始动作不符".into());}
            Paste
        }
        Paste => {
            if !button(world,run,"paste-objects") {return Ok(None);}
            Pasted
        }
        Redo => {
            if !action(world,run,EditorAction::Redo) {return Ok(None);}
            Redone
        }
        Pick(part) => {
            let Some(ids) = active(world, run, TARGET).and_then(parts) else { return Ok(None); };
            if run.object_pointer.is_none() && gltf_tree::validation_node_row(world, ids[part])
                .is_none_or(|row| !ui_visible(world, row)) {
                skin::collapse_skeleton(world, run, window);
                return Ok(None);
            }
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, item(ids[part]))? {
                return Ok(None);
            }
            Picked(part)
        }
        Picked(part) => {
            let Some(ids) = active(world, run, TARGET).and_then(parts) else { return Ok(None); };
            let selection = world.resource::<GlbTreeSelection>();
            if selection.projecting { return Ok(None); }
            let path = run.assets.join(TARGET);
            let properties = selection.properties.as_ref().ok_or("选中武器后缺少实际属性")?;
            if selection.path.as_ref() != Some(&path) || selection.single_item() != Some(item(ids[part]))
                || selection.contains(&path, item(ids[1 - part])) || properties.name != PARTS[part] {
                return Err(format!("{} 未独立选中，或属性仍指向另一件武器", PARTS[part]));
            }
            run.steps.insert(format!("objects_pick_{part}"), json!({"name":properties.name, "node":ids[part]}));
            if part == 0 { Pick(1) } else { SelectClip }
        }
        SelectClip => {
            let Some(session) = active(world, run, TARGET) else { return Ok(None); };
            let id = session.document.clips.get(1).ok_or("缺少新增的拔剑动作")?.source_index;
            if !skin::select_clip(world, run, window, TARGET, id) { return Ok(None); }
            OpenClip
        }
        OpenClip => {
            let Some(session) = active(world, run, TARGET) else { return Ok(None); };
            let id = session.document.clips.get(1).ok_or("打开前拔剑动作已变化")?.source_index;
            if !skin::clip_selected(world, run, TARGET, id) || !button(world, run, "open-clip") {
                return Ok(None);
            }
            Play
        }
        Play => {
            if run.click.is_none() && (world.resource::<AnimationEditorState>().playing
                || weapon_frame(world, run).is_none_or(|(time, _)| time != 0.)) { return Ok(None); }
            if !click_animation(world, run, window, AnimationCommand::TogglePlayback) { return Ok(None); }
            FirstMotion
        }
        FirstMotion | Moving => {
            if !world.resource::<AnimationEditorState>().playing { return Ok(None); }
            let Some((time, [sword, sheath])) = weapon_frame(world, run) else { return Ok(None); };
            if time <= 0. || time >= 1. { return Ok(None); }
            let sample = json!({"time":time,"sword":sword.to_array(),"sheath":sheath.to_array()});
            if step == FirstMotion {
                run.steps.insert("objects_first".into(), sample);
                Moving
            } else {
                let first = run.steps["objects_first"]["time"].as_f64().ok_or("缺少首个播放帧")?;
                if f64::from(time) <= first { return Ok(None); }
                run.steps.insert("objects_moving".into(), sample);
                SeekEnd
            }
        }
        SeekEnd => {
            if !click_animation(world, run, window, AnimationCommand::LastFrame) { return Ok(None); }
            EndPose
        }
        EndPose => {
            let Some((time, [sword, sheath])) = weapon_frame(world, run) else { return Ok(None); };
            let state = world.resource::<AnimationEditorState>();
            if state.playing || time != 1. || state.current().is_none_or(|s| s.position != time) { return Ok(None); }
            run.steps.insert("objects_end".into(), json!({"time":time,"sword":sword.to_array(),"sheath":sheath.to_array()}));
            if !capture_albedo(world, run, "objects-drawn.png")? { return Ok(None); }
            if run.character_mode.as_deref() == Some("object-copy-reopen") {
                return Ok(Some(Stage::Complete));
            }
            Close
        }
        Close => {
            if !click(world, run, window, |_: &AnimationTimelineClose| true) { return Ok(None); }
            Save
        }
        Save => {
            if world.resource::<AnimationEditorState>().timeline_shown() { return Ok(None); }
            if !action(world,run,EditorAction::Save) {return Ok(None);}
            Saved
        }
        Saved => {
            let state=world.resource::<AnimationEditorState>();
            let Some((_,receipt))=state.project_save_receipt.as_ref().filter(|(p,_)|*p==run.assets.join(TARGET))
                else {return Ok(None);};
            receipt.as_ref().map_err(Clone::clone)?;
            let Some(session) = active(world, run, TARGET).filter(|s| !s.dirty() && s.cursor == 1)
                else { return Ok(None); };
            let source=state.sessions.get(&run.assets.join(SOURCE)).ok_or("来源标签意外关闭")?;
            if source.dirty() || !source.history.is_empty() || source.document.nodes.len()!=3 {
                return Err("复制改变了来源草稿".into());
            }
            // glb_publication 由资产刷新系统消费，验收只读单调发布序号和当前会话实际采用的保存版本。
            if state.glb_publication_sequence==0 {
                return Err("缺少目标实际写入发布回执".into());
            }
            let Some((request, digest)) = adopted_digest(run, session)? else { return Ok(None); };
            run.steps.insert("objects_adopted".into(), json!({"request":request,"sha256":digest}));
            run.steps.insert("source_cursor".into(),json!(source.cursor));
            run.steps.insert("objects_saved".into(),json!(receipt));
            run.steps.insert("objects_publication".into(),json!(state.glb_publication_sequence));
            return Ok(Some(Stage::Complete));
        }
    };
    Ok(Some(Stage::ObjectCopy(next)))
}
