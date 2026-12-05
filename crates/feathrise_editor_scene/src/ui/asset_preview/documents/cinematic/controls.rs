//! 原生表单、轨道选区与任意时间试播。每次确认只产生一笔异步文档历史。
use super::{model::*, view::*, *};
use bevy::{input_focus::InputFocus, text::EditableText, ui::RelativeCursorPosition};
use feathrise_cinematic::{CameraKey, Pose};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
pub(super) fn control_pose(t: &Transform) -> Pose {
    Pose {
        translation: t.translation.to_array(),
        rotation: t.rotation.to_array(),
        scale: t.scale.to_array(),
    }
}
pub(super) fn capture_input(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    fields: Query<(&Field, Ref<EditableText>)>,
) {
    if s.timeline.is_none() || active(&docs).as_ref() != s.key.as_ref()
        || s.rendered_form != Some(s.form_revision)
    { return; }
    s.pending_text = false;
    for (kind, input) in &fields {
        if label(*kind, &s).is_none() { continue; }
        if *kind == Field::At && s.drag_preview.is_some() { continue; }
        if super::super::ui_layout::input_pending(&input) {
            s.pending_text = true;
            continue;
        }
        if !input.is_changed() || s.busy() { continue; }
        let d = &mut s.draft;
        let dest = match kind {
            Field::At => &mut d.form.at,
            Field::Length => &mut d.form.length,
            Field::Target => &mut d.form.target,
            Field::Instance => &mut d.form.instance,
            Field::Name => &mut d.form.name,
            Field::Position => &mut d.form.position,
            Field::Rotation => &mut d.form.rotation,
            Field::Scale => &mut d.form.scale,
            Field::Fov => &mut d.form.fov,
            Field::Policy(field) => {
                let Some(dest) = d.policy.field(*field) else { continue };
                dest
            }
        };
        if input.value() != dest.as_str() {
            *dest = input.value().to_string();
            d.policy_changed |= matches!(kind, Field::Policy(_));
        }
    }
    s.protect_form(&mut docs);
}

fn show_settings(s: &mut Studio, t: &Timeline) {
    s.draft = FormDraft {
        settings: true,
        lane: s.draft.lane,
        form: Form { name: t.film.name.clone(), length: t.film.duration.to_string(), ..default() },
        control_camera: t.film.control_camera,
        control_player: t.film.control_player,
        policy: policy::Policy::load(&t.film),
        ..default()
    };
    s.reset_form_baseline();
}
pub(super) fn input(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    mut focus: ResMut<InputFocus>,
    actions: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    markers: Query<(&MarkerWidget, &EditorButtonClick), Changed<EditorButtonClick>>,
    vp: Option<Res<crate::resources::SceneEditorViewportState>>,
    authoring: Option<Res<crate::authoring::EditorAuthoringSession>>,
    camera: Query<(&Transform, &Projection)>,
    selected: Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    mut exports: MessageWriter<
        feathrise_editor_documents_model::cinematic_export::OpenCinematicExport,
    >,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
) {
    if !docs.cinematic_in_scene(&editor, workspace.active_tab) { return; }
    let action = actions.iter().find(|(_, click)| click.is_clicked()).map(|(action, _)| *action);
    if action == Some(Action::Close) {
        if s.pending_text {
            s.notice = "请先确认当前输入再关闭时间轴".into();
            return;
        }
        // 关闭停靠区时后台仍可结清已确认的编辑，未应用的字段随原修订暂存。
        docs.cinematic = None;
        sidebar.leave_cinematic_properties();
        focus.clear();
        return;
    }
    if active(&docs).is_none_or(|key| Some(&key) != s.key.as_ref()) {
        return;
    }
    if let Some((m, _)) = markers.iter().find(|(_, c)| c.is_clicked())
        && let Some(item) = s
            .timeline
            .as_ref()
            .and_then(|t| t.lanes[m.lane.index()].get(m.index))
            .map(|m| m.item)
    {
        sidebar.reveal_cinematic_properties();
        if s.pending_text || s.busy() || s.has_form_edits() && s.draft.selection != Some(item) {
            s.notice = FORM_NOTICE.into();
            return;
        }
        if s.has_form_edits() {
            let at = s.timeline.as_ref().unwrap().lanes[m.lane.index()][m.index].at;
            s.seek(at);
            return;
        }
        s.select(m.lane, Some(item));
        s.draft.selected_marker = m.index;
        return;
    }
    let Some(a) = action else {
        return;
    };
    if s.pending_text {
        s.notice = "请先确认当前输入再操作".into();
        return;
    }
    if matches!(a, Action::Settings | Action::Lane(_) | Action::Previous | Action::Next | Action::UseSelection) {
        sidebar.reveal_cinematic_properties();
    }
    focus.clear();
    let result = (|| -> Result<(), String> {
        if s.has_form_edits() && matches!(a, Action::Lane(_) | Action::Settings | Action::Export
            | Action::Remove | Action::Previous | Action::Next)
        {
            return Err(FORM_NOTICE.into());
        }
        let t = s
            .timeline
            .clone()
            .ok_or("请先修复演出文件，或等待加载完成")?;
        if s.job.is_some() {
            return Err("演出编辑正在处理，请稍候".into());
        }
        match a {
            Action::Lane(l) => s.select(l, None),
            Action::Play => {
                // 构图时的播放头可能停在刚编辑的末个镜头。开始试播从头播放，已试播的帧则原地继续。
                if !s.playing && (!s.previewing || s.cursor >= t.film.duration) {
                    s.cursor = 0.;
                }
                s.playing = !s.playing;
                s.previewing = true;
            }
            Action::PreviewFrame => {
                s.playing = false;
                s.previewing = true;
            }
            Action::Stop => {
                s.playing = false;
                s.sampling = false;
                s.previewing = false;
            }
            Action::Go => {
                let sec = number(&s.draft.form.at)?;
                s.seek(sec);
            }
            Action::Export => {
                let d = docs.current().ok_or("请先保存演出")?;
                if d.dirty() || docs.saved_play_pending() || d.external.warning {
                    return Err("请先保存演出并完成磁盘冲突处理，再导出视频".into());
                }
                if super::super::source::is_project(&d.path) {
                    return Err("视频导出需要位于工程资产根内的演出".into());
                }
                exports.write(
                    feathrise_editor_documents_model::cinematic_export::OpenCinematicExport {
                        asset_root: docs.root.clone(),
                        asset_path: d.disk.path.clone(),
                        name: t.film.name.clone(),
                        scene: authoring
                            .as_ref()
                            .and_then(|session| session.draft.as_ref())
                            .map(|draft| draft.scene_id.as_str().to_owned()),
                    },
                );
            }
            Action::Settings => show_settings(&mut s, &t),
            Action::Discard if s.draft.settings => show_settings(&mut s, &t),
            Action::Discard => {
                let (lane, item, marker, cursor) = (s.draft.lane, s.draft.selection, s.draft.selected_marker, s.cursor);
                s.select(lane, item);
                s.draft.selected_marker = marker;
                s.cursor = cursor;
                s.notice.clear();
            }
            Action::ControlCamera => {
                s.draft.control_camera = !s.draft.control_camera;
                s.refresh();
            }
            Action::ControlPlayer => {
                s.draft.control_player = !s.draft.control_player;
                s.refresh();
            }
            Action::ApplySettings => {
                let e = Edit::Settings {
                    name: s.draft.form.name.trim().to_owned(),
                    duration: number(&s.draft.form.length)?,
                    control_camera: s.draft.control_camera,
                    control_player: s.draft.control_player,
                    policy: s.draft.policy.clone(),
                };
                start(&mut s, &docs, Some(e))?;
            }
            Action::Smooth => {
                s.draft.form.smooth = !s.draft.form.smooth;
                s.refresh();
            }
            Action::Wait => {
                s.draft.form.wait = !s.draft.form.wait;
                s.refresh();
            }
            Action::Policy(action) => {
                if s.draft.settings {
                    s.draft.policy.act(action);
                    use policy::Action::*;
                    s.draft.policy_changed |= !matches!(action, ConditionPrevious | ConditionNext | FinishPrevious | FinishNext);
                    s.refresh();
                }
            }
            Action::Pose | Action::Clip | Action::Subtitle | Action::Yarn => {
                s.draft.kind = match a {
                    Action::Clip => Kind::Clip,
                    Action::Yarn => Kind::Yarn,
                    Action::Subtitle => Kind::Subtitle,
                    _ => Kind::Pose,
                };
                s.refresh();
            }
            Action::Previous | Action::Next => {
                let lane = s.draft.lane;
                let data = &t.lanes[lane.index()];
                if data.is_empty() {
                    return Err("此轨道还没有内容".into());
                }
                let i = if let Some(i) = s
                    .draft.selection
                    .map(|_| s.draft.selected_marker)
                    .filter(|i| *i < data.len())
                {
                    if a == Action::Next {
                        (i + 1) % data.len()
                    } else {
                        (i + data.len() - 1) % data.len()
                    }
                } else if a == Action::Next {
                    data.partition_point(|m| m.at < s.cursor)
                        .min(data.len() - 1)
                } else {
                    data.partition_point(|m| m.at <= s.cursor).saturating_sub(1)
                };
                s.select(lane, Some(data[i].item));
                s.draft.selected_marker = i;
            }
            Action::UseSelection => {
                s.draft.form.target = selected
                    .as_ref()
                    .and_then(|s| s.selected_placement_id.clone())
                    .ok_or("请先在场景树选中要绑定的摆放")?;
                s.refresh();
            }
            Action::New | Action::Replace | Action::Capture => {
                let draft = &s.draft;
                let mut form = draft.form.clone();
                let baseline = &draft.baseline;
                let pose_edited = form.position != baseline.position
                    || form.rotation != baseline.rotation
                    || form.scale != baseline.scale
                    || form.fov != baseline.fov;
                // 新机位未手填构图时，沿用「记录视口机位」的取景逻辑，避免把空表单的原点写入时间轴。
                let new_from_viewport = a == Action::New && draft.lane == Lane::Camera
                    && draft.selection.is_none() && !pose_edited;
                let camera_key = if a == Action::Capture || new_from_viewport {
                    if s.previewing {
                        return Err("退出试播后，才能记录自由视口机位".into());
                    }
                    if pose_edited { return Err(FORM_NOTICE.into()); }
                    let v = vp.as_ref().ok_or("等待活动场景视口")?;
                    let (transform, projection) =
                        camera.get(v.camera).map_err(|_| "活动机位不可用")?;
                    let Projection::Perspective(p) = projection else {
                        return Err("请先将场景视口切到透视，再记录镜头".into());
                    };
                    let time = if a == Action::Capture || form.at == baseline.at {
                        s.cursor
                    } else {
                        number(&form.at)?
                    };
                    form.at = time.to_string();
                    Some(CameraKey {
                        time,
                        pose: control_pose(transform),
                        fov_y_degrees: p.fov.to_degrees(),
                        smooth: form.smooth,
                    })
                } else {
                    None
                };
                // 显式重录才覆盖同一时刻的机位。普通新增仍走文档的键校验。
                let replacement = match a {
                    Action::Replace => Some(draft.selection.ok_or("请先选择要更新的标记")?),
                    Action::Capture => t.film.camera.binary_search_by(|old| {
                        old.time.total_cmp(&s.cursor)
                    }).ok().map(Item::Camera),
                    _ => None,
                };
                let edit = Edit::Set {
                    lane: s.draft.lane,
                    kind: s.draft.kind,
                    form,
                    replace: replacement,
                    camera: camera_key,
                };
                start(&mut s, &docs, Some(edit))?;
            }
            Action::Remove => {
                let item = s.draft.selection.ok_or("请先选定要删除的标记")?;
                start(&mut s, &docs, Some(Edit::Remove(item)))?;
            }
            Action::PickClip | Action::Close => {}
        };
        Ok(())
    })();
    s.protect_form(&mut docs);
    if let Err(e) = result {
        s.notice = e;
    }
}
/// 文件窗口已在后台按真实 GLB 动画表构造行。只接受同一演出、该次属性与工程仍有效的选择。
pub(super) fn picker(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    manager: Option<ResMut<crate::ui::file_manager::FileManagerState>>,
    buttons: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut picked: MessageReader<PickCinematicClip>,
    mut open: Option<ResMut<Messages<crate::ui::file_manager::OpenAnimationPicker>>>,
) {
    let Some(mut manager) = manager else { return };
    let current = active(&docs).filter(|key| Some(key) == s.key.as_ref() && s.draft.kind == Kind::Clip).map(|k| {
        crate::ui::file_manager::ProjectMotionTarget {
            asset_root: docs.root.clone(),
            path: k.path,
            generation: k.generation,
            tab: s.form_revision,
        }
    });
    manager.close_stale_animation_picker(|target| {
        !is_path(&target.path) || Some(target) == current.as_ref()
    });
    if let Some(p) = picked.read().last()
        && Some(&p.target) == current.as_ref()
    {
        manager.finish_animation_picker(&p.target);
        s.draft.form.name = p.name.clone();
        s.refresh();
        s.protect_form(&mut docs);
        return;
    }
    if let Some(target) = current
        && buttons
            .iter()
            .any(|(a, c)| *a == Action::PickClip && c.is_clicked())
        && let Some(open) = open.as_deref_mut()
    {
        open.write(crate::ui::file_manager::OpenAnimationPicker {
            context: manager.service_context(),
            directory: docs.root.clone(),
            target,
        });
    }
}
pub(super) fn seek(
    mut s: ResMut<Studio>,
    docs: Res<DocumentState>,
    mouse: Res<ButtonInput<MouseButton>>,
    rows: Query<(Entity, &LaneWidget, &UiInteraction, &RelativeCursorPosition)>,
    mut drag: Local<Option<Entity>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
) {
    if s.drag_preview.is_some() || active(&docs).is_none_or(|key| Some(&key) != s.key.as_ref())
        || !mouse.pressed(MouseButton::Left)
    {
        *drag = None;
        return;
    }
    if drag.is_none() && mouse.just_pressed(MouseButton::Left) {
        *drag = rows
            .iter()
            .find(|(_, _, input, pos)| **input == UiInteraction::Pressed && pos.cursor_over())
            .map(|r| r.0);
    }
    let Some(entity) = *drag else { return };
    let Ok((_, lane, _, pos)) = rows.get(entity) else {
        return;
    };
    let Some(normal) = pos.normalized else { return };
    let Some(t) = &s.timeline else { return };
    let at = feathrise_editor_ui::animation_timeline::cursor_time(0., t.film.duration, normal.x);
    if let Some(l) = lane.0
        && s.draft.lane != l && !s.has_form_edits() && !s.pending_text && !s.busy()
    {
        s.select(l, None);
        sidebar.reveal_cinematic_properties();
    }
    s.seek(at);
}
