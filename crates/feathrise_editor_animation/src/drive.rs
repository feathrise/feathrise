//! 单槽后台加载、编辑、保存及身份检查；后台计算结束前继续显示上一完整姿态。

use feathrise_editor_animation_model::{host::AnimationHost, media::{AssetPreviewWorkspace, AssetPreviewState}};
use super::{context::AnimationContext, data::AnimationDocument, resources::*};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, futures::check_ready},
};
use std::{path::Path, sync::Arc};

fn load_project_animation(root: &Path, source: &Path) -> Result<Session, String> {
    // 从场景树或文件栏显式打开的 GLB 必须仍位于工程资产根，重载时也不能跟到工程外。
    let root = root.canonicalize().map_err(|error| format!("无法打开工程资产根：{error}"))?;
    let source = source.canonicalize().map_err(|error| format!("无法打开动画文件：{error}"))?;
    if !source.starts_with(&root) {
        return Err("动画文件已离开当前工程资产目录".into());
    }
    AnimationDocument::load(&source).map(Session::new)
}

pub(super) fn drive(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    documents: Res<AnimationHost>,
    time: Res<Time<Real>>,
    runtime: Option<Res<super::preview::PreviewRuntime>>,
    binding: Option<Res<BindingState>>,
    mut state: ResMut<AnimationEditorState>,
) {
    let host = &context.host;
    state.sync_animation_scope(host.tab, host.open && !host.closing && !host.switching_scene, host.weights_own_viewport);
    if state.rig_preview.as_ref().is_some_and(|request| {
        !context.host.open || context.host.closing
            || !request.request.matches(&preview, &media, context.host.tab, documents.asset_root())
    }) {
        state.stop_rig_preview(); // 切模型、项目、代次或单体视图后，旧动作不能接管新画布。
    }
    let desired = preview
        .selected_path
        .as_ref()
        .filter(|path| {
            std::path::Path::new(path).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf")
            }) && preview.external_preview.is_none()
        })
        .map(|path| documents.asset_root().join(path));
    if state.active != desired {
        state.composition_ticket = None;
        state.export_overwrite = None;
        state.active = desired;
        state.playing = false;
        state.drag = None;
        state.timeline_held = false;
        state.pending = None;
        state.failed = None;
        state.status.clear();
        state.model_status.clear();
        state.changed();
        state.source_revision = state.source_revision.wrapping_add(1).max(1);
        let stamp = state.revision;
        if let Some(path) = state.active.clone()
            && let Some(session) = state.sessions.get_mut(&path)
        {
            session.last_used = stamp;
            if !session.dirty() {
                session.source_changed = true;
                session.external_change_confirmed = false;
            }
        }
    }
    let generation = state
        .active
        .clone()
        .zip(preview.model.as_ref().map(|model| model.generation));
    if state.model_generation != generation {
        state.composition_ticket = None;
        state.export_overwrite = None;
        if let Some((path, _)) = &generation {
            // 相同路径的热更新不能覆盖脏草稿；干净会话稍后沿唯一IO槽重新受检读取。
            if state
                .model_generation
                .as_ref()
                .is_some_and(|(old, _)| old == path)
                && let Some(session) = state.sessions.get_mut(path)
            {
                session.source_changed = true;
                session.external_change_confirmed = false;
            }
        }
        state.model_generation = generation;
    }
    // 形态工具暂时接管输入，保留原动作绑定，退回时沿用已加载的双容器。
    state.visible = state.source().is_some() && context.view_available(&preview, &media);
    if state.composition_ticket.is_some() && (!host.open || host.closing || host.switching_scene
        || host.weights_own_viewport || !media.active(host.tab)) {
        state.composition_ticket = None;
    }
    if !state.visible || host.geometry_owns_viewport {
        state.playing = false;
        state.drag = None;
        state.timeline_held = false;
    }

    // 不丢弃旧任务句柄：即使切换文件，旧工作真正结束前仍占唯一并发槽。
    let completed = state
        .work
        .as_mut()
        .and_then(|work| check_ready(&mut work.task));
    if let Some(completed) = completed {
        let work = state.work.take().unwrap();
        let composition_current = state.composition_ticket.take().is_some();
        let changes_view = !matches!(&completed, TaskResult::Released | TaskResult::RigLoad { .. });
        let is_current = state.author_path() == Some(work.path.as_path());
        let current_generation = state
            .model_generation
            .as_ref()
            .filter(|(path, _)| path == &work.path)
            .map(|(_, generation)| *generation);
        let stale_source = state.active.as_ref() == Some(&work.path) && current_generation != work.generation;
        // 同一路径第二次热更新可先于上一轮后台结果到达；保留新标记并沿唯一槽重验最新代。
        // 切到其他文件时仍按原 path 更新其停放会话，不能把正常后台完成误当成串源。
        let imported = matches!(&completed, TaskResult::Edit { action: PendingAction::Edit(Edit::ImportClips { .. }), .. });
        let material = matches!(&completed, TaskResult::Edit { action, .. } if state.sessions.get(&work.path).is_some_and(|s| s.material_action(action)));
        let structure = matches!(&completed, TaskResult::StructureRejected(_))
            || matches!(&completed, TaskResult::Edit { action, .. } if state.sessions.get(&work.path).is_some_and(|s| s.structure_action(action)));
        let asset_edit = material || structure;
        let completed =
            if (stale_source && matches!(&completed, TaskResult::Unchanged | TaskResult::DirtySourceChanged | TaskResult::Load(_)))
                || (imported && (!composition_current || !is_current || stale_source))
                // 同文件材质撤销编辑的是已冻结的作者草稿。子资产在原路径换代不能吞掉用户刚确认的历史动作。
                || (asset_edit && (!is_current || !host.open || host.closing || host.switching_scene || host.weights_own_viewport || !media.active(host.tab)))
                || (structure && stale_source) {
                if stale_source && let Some(session) = state.sessions.get_mut(&work.path) {
                    session.source_changed = true;
                    session.external_change_confirmed = false;
                }
                state.failed = None;
                if is_current {
                    state.status = if stale_source { "GLB 来源已更新，正在复验磁盘文件" }
                        else { "目标视图已切换，本次编辑已取消" }.to_owned();
                    if structure { state.structure_feedback = Some(state.status.clone()); }
                }
                debug_assert!(state.retired.is_none());
                state.retired = Some(Retired::Result(completed));
                None
            } else {
                Some(completed)
            };
        if let Some(completed) = completed {
            match completed {
                TaskResult::Exported(result) => {
                    if is_current {
                        state.selection_written = matches!(result, Ok(SelectionOutput::Written(_)));
                        state.status = match result {
                            Ok(SelectionOutput::Written(path)) => format!("所选内容已另存为 {}", path.display()),
                            Ok(SelectionOutput::ConfirmOverwrite { path, baseline }) if composition_current => {
                                let status = format!("目标已存在，确认覆盖 {} 或更改文件名", path.display());
                                if let Some(session) = state.sessions.get(&work.path) {
                                    state.export_overwrite = Some((Arc::downgrade(&session.document), path, baseline));
                                }
                                status
                            }
                            Ok(SelectionOutput::ConfirmOverwrite { .. }) => "来源文件已改变，请重新选择另存内容".to_owned(),
                            Err(error) => error,
                        };
                    }
                }
                TaskResult::Copied(result) => match result {
                    Ok(clipboard) => {
                        if let Some(old) = state.clipboard.replace(clipboard) {
                            state.retired = Some(Retired::Clipboard(old));
                        }
                        if is_current {
                            state.status = "已复制选中关键帧；移动播放头后粘贴".into();
                        }
                    }
                    Err(error) => {
                        if is_current {
                            state.status = error;
                        }
                    }
                },
                TaskResult::Released => {}
                TaskResult::StructureRejected(error) => {
                    if is_current {
                        state.status = error.clone();
                        state.structure_feedback = Some(error);
                    }
                }
                TaskResult::RigLoad { ticket, result } => super::request::adopt(&mut state, ticket, result),
                TaskResult::Unchanged => {
                    if let Some(session) = state.sessions.get_mut(&work.path) {
                        session.source_changed = false;
                        session.external_change_confirmed = false;
                    }
                    if is_current {
                        state.status = "磁盘动作未变化，已保留原草稿与历史".to_owned();
                    }
                }
                TaskResult::DirtySourceChanged => {
                    if let Some(session) = state.sessions.get_mut(&work.path) {
                        session.source_changed = true;
                        session.external_change_confirmed = true;
                    }
                    if is_current { state.status = "磁盘 GLB 已被其他工具修改，当前草稿与历史已保留".into(); }
                }
                TaskResult::Load(result) => match result {
                    Ok(mut session) => {
                        session.last_used = state.revision;
                        // 同路径重载不改变用户收起或展开面板的选择。
                        session.timeline_open = state.sessions.get(&work.path).is_some_and(|previous| previous.timeline_open);
                        if let Some(previous) = state.sessions.insert(work.path, session) {
                            debug_assert!(state.retired.is_none());
                            state.retired = Some(Retired::Session(previous));
                        }
                        if is_current {
                            state.status = "已载入动画数据".to_owned();
                            state.source_revision = state.source_revision.wrapping_add(1).max(1);
                        }
                    }
                    Err(error) => {
                        if is_current {
                            state.failed = Some(work.path);
                            state.status = error;
                        }
                    }
                },
                TaskResult::Edit {
                    document,
                    action,
                    key,
                    target,
                    selection,
                } => match document {
                    Ok((document, metadata)) => {
                        let created_clip = matches!(&action, PendingAction::Edit(Edit::AppendClip(_)));
                        let mut clips_changed = false;
                        let mut channels_changed = false;
                        let document = Arc::new(document);
                        let fps = state.fps;
                        let tool = state.pose_tool;
                        let retired = if let Some(session) = state.sessions.get_mut(&work.path) {
                            let previous = std::mem::replace(&mut session.document, document);
                            let previous_metadata = metadata.map(|next| std::mem::replace(&mut session.metadata, next));
                            let mut retired_history = Vec::new();
                            let applied_edit = match &action {
                                PendingAction::Edit(edit) => Some(edit),
                                PendingAction::Undo => session.cursor.checked_sub(1).and_then(|i| session.history.get(i)),
                                PendingAction::Redo => session.history.get(session.cursor),
                                _ => None,
                            };
                            let renamed_clip = matches!(applied_edit, Some(Edit::RenameClip { .. }));
                            let pose_bone = session.selected_node.filter(|_| session.clip == target.0
                                && matches!(applied_edit, Some(Edit::Channels { preserve_pose_bone: true, .. })));
                            let resized = match applied_edit {
                                Some(Edit::Channels { duration: Some(change), .. }) => Some(if matches!(action, PendingAction::Undo) {
                                    (change.after, change.before)
                                } else { (change.before, change.after) }),
                                _ => None,
                            };
                            // 切换插值只改变通道采样，保留同轨道的活动键与跨键选区，使切线可立即拖动。
                            let keep_keys = matches!(applied_edit, Some(Edit::Interpolation { .. }))
                                && session.clip == target.0 && session.channel == Some(target.1);
                            match action {
                                PendingAction::Edit(edit) => {
                                    if session
                                        .saved_cursor
                                        .is_some_and(|saved| saved > session.cursor)
                                    {
                                        session.saved_cursor = None;
                                    }
                                    retired_history = session.history.split_off(session.cursor);
                                    session.history.push(edit);
                                    session.cursor += 1;
                                }
                                PendingAction::Undo => session.cursor -= 1,
                                PendingAction::Redo => session.cursor += 1,
                                PendingAction::Save
                                | PendingAction::Reload
                                | PendingAction::Command(_) => unreachable!(),
                            }
                            if !asset_edit { session.pose = None; }
                            if structure { session.selected_node = session.selected_node.filter(|&node| node < session.document.nodes.len()); }
                            clips_changed = previous.clips.len() != session.document.clips.len();
                            channels_changed = !clips_changed && !asset_edit
                                && session.document.clips.get(target.0).zip(previous.clips.get(target.0))
                                    .is_some_and(|(next, old)| next.channels.len() != old.channels.len());
                            // 旧树的折叠索引随旧文档在后台释放，不在采用帧清空大容器。
                            let previous_tree = (clips_changed || channels_changed || structure)
                                .then(|| session.reset_channel_tree());
                            if clips_changed || (renamed_clip || resized.is_some()) && session.clip != target.0 {
                                // 删除后选列表中相邻的片段，撤销删除直接选中还原的身份。
                                session.select_clip(target.0);
                            } else if let Some((from, to)) = resized {
                                super::timeline::rescale_view(session, from, to, fps);
                            } else if let Some(node) = pose_bone {
                                let channel = session.channel.filter(|&i| session.document.clips[session.clip].channels
                                    .get(i).is_some_and(|track| track.node == node));
                                session.select_channel_row(node, channel);
                                if channels_changed {
                                    session.select_tool_channel(tool);
                                    session.locate_node(node);
                                }
                                session.position = session.position.min(session.metadata.durations[session.clip]);
                            } else if !renamed_clip && !asset_edit {
                                let channels = &session.document.clips[target.0].channels;
                                let clip_changed = session.clip != target.0;
                                session.clip = target.0;
                                // 撤销最后一组新增轨道后，原锚定通道可能已随组删除。
                                session.channel = channels.len().checked_sub(1).map(|last| target.1.min(last));
                                if !keep_keys {
                                    session.key = session.channel.filter(|&channel| channel == target.1).and(key);
                                    session.selected = selection.unwrap_or_default();
                                    session.position = session.key
                                        .and_then(|index| channels.get(target.1)?.keys.get(index))
                                        .map_or(session.position.min(session.metadata.durations[session.clip]), |key| key.time);
                                }
                                session.selected_node = session.channel.map(|channel| channels[channel].node)
                                    .or(session.selected_node);
                                if (clip_changed || channels_changed) && let Some(node) = session.selected_node {
                                    session.locate_node(node);
                                }
                            }
                            Retired::Document {
                                document: previous,
                                metadata: previous_metadata,
                                history: retired_history,
                                tree: previous_tree,
                            }
                        } else {
                            Retired::Document {
                                document,
                                metadata,
                                history: Vec::new(),
                                tree: None,
                            }
                        };
                        debug_assert!(state.retired.is_none());
                        state.retired = Some(retired);
                        if is_current {
                            if clips_changed && !stale_source {
                                let selected = state.select_current_clip();
                                if created_clip && selected && let Some(session) = state.current_mut() {
                                    // 新建动作也是显式动画操作；展示时间轴，但仍须手动进入动画编辑。
                                    session.timeline_open = true;
                                }
                            }
                            if (clips_changed || channels_changed) && !stale_source && binding.as_ref().is_some_and(|binding| {
                                binding.identity.as_ref().is_some_and(|identity| identity.source == work.path
                                    && (identity.embedded_generation.is_none() || binding.mapping.is_none() || binding.failed))
                            }) {
                                // 同源 Scene0 的已就绪映射包含全部节点。失败/在途映射及外部绑定按新通道复验。
                                state.model_binding_revision = state.model_binding_revision.wrapping_add(1);
                            }
                            state.status = if structure {
                                "GLB 结构草稿已更新，保存后刷新模型预览"
                            } else if material {
                                "材质槽草稿已更新"
                            } else if created_clip && !stale_source {
                                "新动画已创建，可进入动画编辑"
                            } else {
                                "动画草稿已更新"
                            }.to_owned();
                            if structure { state.structure_feedback = Some(state.status.clone()); }
                        }
                    }
                    Err(error) => {
                        if is_current {
                            state.status = error;
                        }
                    }
                },
                TaskResult::Save(result) => {
                    state.project_save_receipt = Some((work.path.clone(), result.as_ref().map(|_| ()).map_err(Clone::clone)));
                    match result {
                    Ok(document) => {
                        let saved_asset = state.sessions.get(&work.path).is_some_and(|session|
                            session.document.has_structure_draft() || session.document.has_material_draft());
                        let document = Arc::new(document);
                        let previous = if let Some(session) = state.sessions.get_mut(&work.path) {
                            let previous = std::mem::replace(&mut session.document, document);
                            session.saved_cursor = Some(session.cursor);
                            session.source_changed = stale_source;
                            session.external_change_confirmed = false;
                            previous
                        } else {
                            document
                        };
                        debug_assert!(state.retired.is_none());
                        state.retired = Some(Retired::Document {
                            document: previous,
                            metadata: None,
                            history: Vec::new(),
                            tree: None,
                        });
                        if is_current {
                            state.status = if saved_asset { "文档草稿已保存到原 GLB" }
                                else { "动画已原子保存到原GLB；重新加载可复用修改后的动作" }.to_owned();
                        }
                    }
                    Err(error) => {
                        if is_current {
                            state.status = format!("保存失败，草稿保留：{error}");
                        }
                    }
                    }
                },
            }
        }
        if is_current && changes_view {
            state.changed();
        }
    }
    super::request::advance_directory_pick(&mut state, &context, &media, documents.asset_root());
    if state.work.is_none() && state.retired.is_some() {
        // 释放占用原作者工作槽，不 detach GC；旧结果完整归还前不再启动下一份大文档工作。
        let retired = state.retired.take().expect("已确认单份待释放所有权");
        let path = state.active.clone().unwrap_or_default();
        let generation = state
            .model_generation
            .as_ref()
            .filter(|(source, _)| source == &path)
            .map(|(_, generation)| *generation);
        state.work = Some(Work {
            path,
            generation,
            saving: false,
            task: AsyncComputeTaskPool::get().spawn(async move {
                retired.release();
                TaskResult::Released
            }),
        });
    } else if state.work.is_none() {
        if state.in_place_rig_preview() {
            // 工程动作选择仍使用原单槽。就绪后写操作和保存采用同一源会话。
            if let Some(action) = state.pending.take() {
                launch(&mut state, action, documents.asset_root());
            } else {
                super::request::launch(&mut state);
            }
        } else if let Some(path) = state.active.clone().filter(|path| {
            !state.sessions.contains_key(path) && state.failed.as_ref() != Some(path)
        }) {
            let retired = match state.make_room_for_session(&path) {
                Ok(retired) => retired,
                Err(error) => {
                    state.failed = Some(path);
                    state.status = error.to_owned();
                    return;
                }
            };
            state.status = "正在后台读取GLB动作与骨骼通道".to_owned();
            let source = path.clone();
            let root = documents.asset_root().to_owned();
            let generation = state
                .model_generation
                .as_ref()
                .filter(|(current, _)| current == &path)
                .map(|(_, generation)| *generation);
            state.work = Some(Work {
                path,
                generation,
                saving: false,
                task: IoTaskPool::get().spawn(async move {
                    drop(retired); // 大曲线和历史的最后引用也在单一后台槽释放。
                    TaskResult::Load(load_project_animation(&root, &source))
                }),
            });
        } else if let Some(action) = state.pending.take() {
            launch(&mut state, action, documents.asset_root());
        } else if state.failed != state.active
            && state
                .current()
                .is_some_and(|session| session.source_changed && (!session.dirty() || !session.external_change_confirmed))
        {
            launch(&mut state, PendingAction::Reload, documents.asset_root());
        }
    }
    // 真实角色的姿态容器就绪后再推进播放头，首帧和换片段不会被后台准备耗掉。
    let wait_for_model = state.in_place_rig_preview() || (state.playing && binding.as_ref().is_some_and(|binding| {
        super::binding::embedded_target(&state, &preview, documents.asset_root())
            .is_some_and(|(_, generation)| !binding.failed || binding.identity.as_ref().is_none_or(|id| {
                id.embedded_generation != Some(generation) || id.revision != state.source_revision()
                    || id.request != state.model_binding_revision || state.source() != Some(id.source.as_path())
            }))
    }));
    if state.visible && state.playing && !state.busy()
        && (!wait_for_model || preview.render_visible
            && runtime.as_ref().is_some_and(|runtime| runtime.rig_pose_published(&state)))
    {
        let delta = time.delta_secs().min(0.1) * state.speed;
        let looping = state.looping;
        let mut ended = false;
        if let Some(session) = state.current_mut() {
            let duration = session
                .metadata
                .durations
                .get(session.clip)
                .copied()
                .unwrap_or(0.0);
            if duration <= 0.0 {
                ended = true;
            } else {
                let position = session.position + delta;
                session.position = if looping {
                    position.rem_euclid(duration)
                } else {
                    position.min(duration)
                };
                ended = !looping && position >= duration;
            }
        }
        if ended {
            state.playing = false;
        }
    }
}

fn launch(state: &mut AnimationEditorState, action: PendingAction, asset_root: &Path) {
    // 任务采用前再核对当前权限。活动 GLB 退出编辑后，顶栏仍能保存已提交的草稿。
    let material = state.current().is_some_and(|s| s.material_action(&action));
    let structure = state.current().is_some_and(|s| s.structure_action(&action));
    let save_draft = matches!(&action, PendingAction::Save) && state.current().is_some_and(|session| {
        !session.document.read_only && session.pose.is_none() && session.dirty()
    });
    if !state.editable() && !material && !structure && !save_draft && !matches!(&action,
        PendingAction::Reload
            | PendingAction::Command(super::editing::Command::Copy { .. } | super::editing::Command::CreateClip
                | super::editing::Command::ImportClips { .. })
    ) {
        return;
    }
    if matches!(&action, PendingAction::Command(super::editing::Command::CreateClip | super::editing::Command::ImportClips { .. })) && !state.can_create_clip() {
        return;
    }
    let Some(path) = state.author_path().map(std::path::Path::to_path_buf) else {
        return;
    };
    let Some(session) = state.current() else {
        return;
    };
    let snapshot = session.document.clone();
    let generation = state
        .model_generation
        .as_ref()
        .filter(|(current, _)| current == &path)
        .map(|(_, generation)| *generation);
    if let PendingAction::Command(command) = action {
        state.playing = false;
        if matches!(command, super::editing::Command::ImportClips { .. }) {
            state.composition_ticket = Some(Arc::new(()));
        }
        state.work = Some(Work {
            path,
            generation,
            saving: false,
            task: AsyncComputeTaskPool::get().spawn(async move {
                if let super::editing::Command::Copy {
                    clip,
                    selection,
                    source,
                } = command
                {
                    return TaskResult::Copied(super::editing::copy(
                        &snapshot, clip, &selection, source,
                    ));
                }
                if snapshot.read_only {
                    return TaskResult::Copied(Err("该动画为只读".into()));
                }
                let selection = if let super::editing::Command::Move {
                    selection, delta, ..
                } = &command
                {
                    Some(super::types::KeySelection(
                        selection
                            .0
                            .iter()
                            .map(|&(c, a, b)| (c, a + delta, b + delta))
                            .collect(),
                    ))
                } else {
                    None
                };
                match super::editing::build(&snapshot, command) {
                    Ok(edit) => {
                        let mut document = (*snapshot).clone();
                        let result = edit.apply(&mut document, true).map(|_| {
                            let metadata = Some(Metadata::new(&document));
                            (document, metadata)
                        });
                        let target = edit.target();
                        TaskResult::Edit {
                            document: result,
                            action: PendingAction::Edit(edit),
                            key: None,
                            target,
                            selection,
                        }
                    }
                    Err(error) => TaskResult::Copied(Err(error)),
                }
            }),
        });
        return;
    }
    if matches!(action, PendingAction::Reload) {
        let keep_draft = session.dirty();
        state.failed = None;
        state.status = "正在后台重新载入动作".to_owned();
        let source = path.clone();
        let root = asset_root.to_owned();
        state.work = Some(Work {
            path,
            generation,
            saving: false,
            task: IoTaskPool::get().spawn(async move {
                match snapshot.disk_unchanged(&source) {
                    Ok(true) => TaskResult::Unchanged,
                    Ok(false) if keep_draft => TaskResult::DirtySourceChanged,
                    Ok(false) => {
                        TaskResult::Load(load_project_animation(&root, &source))
                    }
                    Err(error) => TaskResult::Load(Err(error)),
                }
            }),
        });
        return;
    }
    if snapshot.read_only {
        return;
    }
    if matches!(action, PendingAction::Save) {
        if let Err(error) = launch_save(state, &path) {
            state.status = error;
        }
    } else {
        let edit = match &action {
            PendingAction::Edit(edit) => edit.clone(),
            PendingAction::Undo => {
                let Some(edit) = session
                    .cursor
                    .checked_sub(1)
                    .and_then(|i| session.history.get(i))
                else {
                    return;
                };
                edit.clone()
            }
            PendingAction::Redo => {
                let Some(edit) = session.history.get(session.cursor) else {
                    return;
                };
                edit.clone()
            }
            PendingAction::Save | PendingAction::Reload | PendingAction::Command(_) => {
                unreachable!()
            }
        };
        let forward = !matches!(action, PendingAction::Undo);
        if !material { state.playing = false; }
        state.work = Some(Work {
            path,
            generation,
            saving: false,
            task: AsyncComputeTaskPool::get().spawn(async move {
                let mut action = action;
                let mut document = (*snapshot).clone(); // 大曲线复制发生在后台；原草稿在失败时仍完整可用。
                let result = edit.apply(&mut document, forward);
                let key = result.as_ref().ok().copied().flatten();
                // 历史记录保存实际归一化值及完整样条切线，重做不依赖事后曲线重采样。
                if let (
                    PendingAction::Edit(Edit::Key {
                        after: Some(after), ..
                    }),
                    Some(index),
                ) = (&mut action, key)
                {
                    let (clip, channel) = edit.target();
                    *after = document.clips[clip].channels[channel].keys[index].clone();
                }
                let document = result.map(|_| {
                    let metadata = (!material).then(|| Metadata::new(&document));
                    (document, metadata)
                });
                TaskResult::Edit {
                    document,
                    action,
                    key,
                    target: edit.target(),
                    selection: None,
                }
            }),
        });
    }
}

/// 单个源GLB的唯一保存启动分支；原动画按钮与工程保存全部共同使用。
pub(super) fn launch_save(state: &mut AnimationEditorState, path: &std::path::Path) -> Result<(), String> {
    if state.busy() { return Err("动画任务尚未完成，请等待后再保存".into()); }
    let session = state.sessions.get(path).ok_or("动画源会话已变化")?;
    if session.pose.is_some() { return Err("请先插入或重置未提交姿态，再保存动画".into()); }
    let snapshot = session.document.clone();
    if snapshot.read_only { return Err("该动画源为只读，草稿已保留".into()); }
    let generation = state.model_generation.as_ref()
        .filter(|(current, _)| current == path).map(|(_, generation)| *generation);
    let path = path.to_path_buf();
    let source = path.clone();
    state.project_save_receipt = None;
    state.status = if snapshot.has_material_draft() || snapshot.has_structure_draft() { "正在校验磁盘版本并保存 GLB" }
        else { "正在后台校验磁盘版本并保存动画" }.to_owned();
    state.work = Some(Work {
        path, generation, saving: true,
        task: IoTaskPool::get().spawn(async move { TaskResult::Save(snapshot.save_rebased(&source)) }),
    });
    Ok(())
}
