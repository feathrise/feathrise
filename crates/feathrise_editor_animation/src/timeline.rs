//! GLB 动作会话与公共时间轴之间的数据适配，写入沿用原后台事务和文件历史。

use std::{path::PathBuf, sync::{Arc, Weak}};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    host::AnimationHost,
    media::{AssetPreviewState, AssetPreviewWorkspace},
    request::GlbTreeSelection,
};
use feathrise_editor_core::animation_timeline::{ChannelTreeRow, Viewport};
use feathrise_editor_ui::{
    animation_timeline::{active_channel_labels, channel_caption, panel::{self, Action, Host, PanelKeys, PanelRow, PanelState, RowId}},
    localization::EditorLocale,
};
use super::{
    components::AnimationAction, context::AnimationContext, data::AnimationDocument,
    resources::{AnimationEditorState, PendingAction, Session}, types::KeySelection,
};
mod events;

pub(super) fn viewport(session: &Session) -> Viewport {
    Viewport { start: session.window_start, span: session.window_span,
        page: session.page, page_size: session.page_size }
}

pub(super) fn apply_viewport(session: &mut Session, view: Viewport) {
    session.window_start = view.start;
    session.window_span = view.span;
    session.page = view.page;
    session.page_size = view.page_size;
}

/// 整体变速及其撤销保持播放头姿态、视区和活动键。旧框选以原秒值记录，重新落到活动键。
pub(super) fn rescale_view(session: &mut Session, from: f32, to: f32, fps: u32) {
    let ratio = f64::from(to) / f64::from(from);
    let scaled = |time: f32| (f64::from(time) * ratio) as f32;
    session.position = scaled(session.position).min(to);
    let mut view = viewport(session);
    view.start = scaled(view.start);
    view.span = scaled(view.span);
    view.sanitize(to, fps);
    apply_viewport(session, view);
    session.selected = session.channel.zip(session.key)
        .map(|(channel, key)| KeySelection::single(channel, session.document.clips[session.clip].channels[channel].keys[key].time))
        .unwrap_or_default();
}

/// 片段、源模型代或文档被替换后作废旧输入。选骨、定位与拖动不换代。
#[derive(Resource, Default)]
pub(super) struct InputBinding {
    path: PathBuf,
    document: Weak<AnimationDocument>,
    source_revision: u64,
    clip: usize,
    generation: u64,
    rows_at: Option<(u64, usize, usize, EditorLocale)>,
}

impl InputBinding {
    fn matches(&self, state: &AnimationEditorState, session: &Session) -> bool {
        state.source() == Some(self.path.as_path())
            && self.source_revision == state.source_revision()
            && self.clip == session.clip
            && self.document.ptr_eq(&Arc::downgrade(&session.document))
    }
}

/// 借用整条原始曲线作二分命中。弱引用让上一代大文档仍由原后台退役任务析构。
struct TrackKeys {
    document: Weak<AnimationDocument>,
    clip: usize,
    track: usize,
    selection: Arc<KeySelection>,
}

impl PanelKeys for TrackKeys {
    fn len(&self) -> usize {
        self.document.upgrade().map_or(0, |doc| doc.clips[self.clip].channels[self.track].keys.len())
    }

    fn time(&self, index: usize) -> f32 {
        self.document.upgrade().map_or(f32::NAN, |doc| doc.clips[self.clip].channels[self.track].keys[index].time)
    }

    fn selected(&self, index: usize) -> bool {
        self.selection.contains(self.track, self.time(index))
    }
}

/// 播放头、翻页和缩放由公共组件直接产生 Seek / SetViewport，GLB 仅翻译文档级命令。
fn domain_action(action: Action) -> Option<AnimationAction> {
    use AnimationAction as Glb;
    Some(match action {
        Action::Play => Glb::TogglePlayback, Action::PlaybackMode => Glb::ToggleLoop,
        Action::InsertKey => Glb::InsertKey, Action::DeleteKeys => Glb::DeleteKey,
        Action::Copy => Glb::CopyKeys, Action::Paste => Glb::PasteKeys,
        Action::Undo => Glb::Undo, Action::Redo => Glb::Redo,
        _ => return None,
    })
}

pub(super) fn panel_action(action: AnimationAction) -> Option<Action> {
    Action::ANIMATION.iter().copied().find(|&common| domain_action(common) == Some(action))
}

/// 仅查询当前会话的能力，播放栏刷新不采样形态键数值或复制整份选区。
pub(super) fn enabled(action: Action, state: &AnimationEditorState, session: &Session, writing: bool) -> bool {
    if state.playback_busy() || super::quality::repair::active(state) { return false; }
    let author = writing && state.editable();
    match action {
        Action::PreviousKey | Action::NextKey | Action::Copy if state.mix_preview().is_some() => false,
        Action::Undo => author && (session.cursor > 0 || session.pose.is_some()),
        Action::Redo => author && session.cursor < session.history.len(),
        _ if session.document.clips.get(session.clip).is_none() && state.mix_preview().is_none() => false,
        Action::PreviousKey | Action::NextKey => session.pose.is_none()
            && session.keying_tracks.iter().any(|row| !session.document.clips[session.clip].channels[row].keys.is_empty()),
        Action::InsertKey => author && session.channel.is_some() && session.pose.is_none(),
        Action::DeleteKeys => author && session.pose.is_none() && (!session.selected.0.is_empty() || session.key.is_some()),
        Action::Copy => !session.selected.0.is_empty() && (!state.in_place_rig_preview() || author),
        Action::Paste => author && session.pose.is_none() && state.clipboard.is_some(),
        Action::Play => session.pose.is_none() && state.playback_duration() > 0.0,
        _ => true,
    }
}

fn project_rows(session: &Session, locale: EditorLocale, preview: Option<&super::resources::MixDraft>) -> Vec<PanelRow> {
    if let Some(draft) = preview {
        let preview = draft.preview.as_ref().unwrap();
        let events = &preview.snapshot.clip.events;
        let count = usize::from(!events.is_empty());
        return (session.page..(session.page + session.page_size).min(count + draft.layers.len())).map(|row| {
            if row < count { return events::row(events, &preview.events, locale); }
            super::mix::layer_row(session, draft, row - count)
        }).collect();
    }
    let selection = Arc::new(session.selected.clone());
    let document = Arc::downgrade(&session.document);
    let clip = &session.document.clips[session.clip];
    let events = &clip.events;
    let first = (session.page == 0 && !events.is_empty()).then(|| {
        events::row(events, &session.metadata.event_order[session.clip], locale)
    });
    first.into_iter().chain(session.visible_tree_rows().into_iter().map(|row| match row {
        ChannelTreeRow::Group { node, expanded } => {
            let object = session.document.nodes.get(node);
            let expandable = session.metadata.channel_trees[session.clip].is_parent(node)
                || session.metadata.channels_by_node[session.clip].contains_key(&node);
            PanelRow {
                id: RowId::Group(node),
                selectable: object.is_some(),
                label: object.map_or_else(|| locale.text("animation.channel.bones").to_owned(), |n| n.name.clone()),
                nested: session.metadata.joints.contains(&node),
                expanded: expandable.then_some(expanded),
                selected: session.selected_node == Some(node),
                keys: None,
            }
        },
        ChannelTreeRow::Channel(track) => PanelRow {
            id: RowId::Track(track),
            selectable: true,
            label: channel_caption(&clip.channels[track].path, locale).to_owned(),
            nested: session.metadata.joints.contains(&clip.channels[track].node),
            expanded: None,
            selected: session.keying_tracks.contains(track),
            keys: Some(Arc::new(TrackKeys {
                document: document.clone(), clip: session.clip, track, selection: selection.clone(),
            })),
        },
    })).collect()
}

pub(super) fn prepare(
    context: AnimationContext, preview: Res<AssetPreviewState>, media: Res<AssetPreviewWorkspace>,
    host: Res<AnimationHost>, state: Res<AnimationEditorState>, mut binding: ResMut<InputBinding>,
    management: Option<Res<super::clip_management::ClipManagement>>,
    scene: Option<Res<feathrise_editor_animation_model::assembly::SceneTimelineHost>>,
    locale: Option<Res<EditorLocale>>, mut panels: Query<(&Host, &mut PanelState)>,
) {
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Animation) else { return; };
    if scene.is_some_and(|scene| scene.open) {
        if management.is_some_and(|menu| menu.open()) { panel.can_start = false; panel.allow_shortcuts = false; }
        // 渲染实体不换代，仍须废弃旧资产绑定，防止此前按下的键作用于场景。
        binding.document = Weak::new();
        binding.rows_at = None;
        return;
    }
    let session = state.current().filter(|s| state.visible() && !state.weight_rest_active()
        // 中央时间轴收起后撤销其输入身份，不能继续占用建模快捷键或鼠标。
        && (media.animation_target(host.tab).is_none() || state.timeline_shown())
        && (s.clip < s.document.clips.len() || state.mix_preview().is_some()) && context.view_present(&preview, &media)
        && context.source_matches(&state, &preview, &media, host.asset_root()));
    let Some(session) = session else {
        panel.identity = None;
        panel.active_channel = None;
        panel.rows.clear();
        panel.row_count = 0;
        panel.controls.clear();
        binding.rows_at = None;
        return;
    };
    if panel.identity.is_none() || !binding.matches(&state, session) {
        binding.path = state.source().expect("已核对当前动作来源").into();
        binding.document = Arc::downgrade(&session.document);
        binding.clip = session.clip;
        binding.source_revision = state.source_revision();
        binding.generation = binding.generation.wrapping_add(2);
        binding.rows_at = None;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let mixing = state.trial_draft().filter(|d| d.preview.is_some());
    let rows_at = (state.revision, session.page, session.page_size, locale);
    if binding.rows_at != Some(rows_at) {
        panel.rows = project_rows(session, locale, mixing);
        // 插键写入所选通道，不根据树上当前可见的首行或姿势工具推断目标。
        panel.active_channel = session.selected_node.filter(|_| mixing.is_none()).and_then(|node| {
            let channels = &session.document.clips[session.clip].channels;
            let paths = session.keying_tracks.iter().map(|row| channels[row].path.as_str());
            active_channel_labels(&session.document.nodes[node].name, paths, locale)
        });
        binding.rows_at = Some(rows_at);
    }
    let allowed = context.window_accepts_input() && state.drag.is_none() && !state.pose_mouse_owned && !host.scene_dragging
        && !management.is_some_and(|management| management.open())
        && !host.geometry_owns_viewport
        && context.numeric.as_ref().is_none_or(|input| input.entity.is_none())
        && context.numeric_text.as_ref().is_none_or(|input| input.entity.is_none())
        && context.text.as_ref().is_none_or(|input| !input.block_shortcuts);
    let writing = state.editing_animation() && !host.weights_own_viewport;
    panel.identity = Some(binding.generation);
    panel.viewport = viewport(session);
    panel.row_count = mixing.map_or_else(|| session.tree_len(), |d|
        d.layers.len() + usize::from(!d.preview.as_ref().unwrap().snapshot.clip.events.is_empty()));
    panel.fps = state.fps;
    panel.playing = state.playing;
    panel.speed = state.speed;
    panel.position = session.position;
    panel.duration = state.playback_duration();
    panel.set_playback(state.playback);
    // 预览冻结写入，仍由当前时间轴消耗撤销等快捷键，避免同屏场景接收这次按键。
    panel.allow_shortcuts = allowed && !context.text_input_focused();
    let allowed = allowed && !super::quality::repair::active(&state);
    panel.editable = allowed && writing && state.editable() && !state.busy();
    panel.can_seek = allowed && session.pose.is_none() && !state.playback_busy();
    panel.can_start = allowed && !state.playback_busy();
    panel.shared_document_commands = host.shared_document_commands;
    panel.animation_controls(writing, |action| enabled(action, &state, session, writing));
}

pub(super) fn choose_row(state: &mut AnimationEditorState, row: RowId, disclosure: bool, additive: bool) {
    let tool = state.pose_tool;
    let Some(s) = state.current_mut() else { return; };
    match row {
        RowId::Events => return,
        RowId::Group(node) if disclosure => s.toggle_group(node),
        RowId::Group(node) => {
            s.select_channel_row(node, None);
            s.select_tool_channel(tool);
        }
        RowId::Track(index) => {
            let Some(track) = s.document.clips[s.clip].channels.get(index) else { return; };
            // 通道多选限于同一对象，避免按住 Ctrl 换骨骼时误给上个对象插帧。
            s.keying_tracks.select(&mut s.channel, index, additive && s.selected_node == Some(track.node));
            s.selected_node = Some(track.node);
            s.selected.0.clear();
            s.key = None;
        }
    }
    state.changed();
}

struct GlbTimeline<'a> {
    state: &'a mut AnimationEditorState,
    tree: Option<&'a mut GlbTreeSelection>,
}

impl GlbTimeline<'_> {
    fn session(&self) -> &Session { self.state.current().expect("已核对当前片段") }
}

impl panel::TimelineDocument for GlbTimeline<'_> {
    type Key = super::data::Keyframe;
    fn busy(&self) -> bool { self.state.playback_busy() }
    fn can_seek(&self) -> bool { self.session().pose.is_none() }
    fn editable(&self) -> bool { self.state.editable() }

    fn playback(&self) -> panel::Playback {
        let session = self.session();
        panel::Playback { position: f64::from(session.position), duration: self.state.playback_duration(),
            playing: self.state.playing, fps: self.state.fps }
    }

    fn set_playhead(&mut self, seconds: f64, playing: bool) {
        self.state.seek(seconds as f32);
        self.state.playing = playing;
    }

    fn viewport(&self) -> Viewport { viewport(self.session()) }
    fn set_viewport(&mut self, view: Viewport, fps: Option<u32>) {
        apply_viewport(self.state.current_mut().expect("已核对当前片段"), view);
        if let Some(fps) = fps {
            self.state.fps = fps;
            self.state.changed();
        }
    }
    fn set_speed(&mut self, speed: f32) { self.state.speed = speed; }
    fn set_groups_expanded(&mut self, expanded: bool) {
        self.state.current_mut().expect("已核对当前片段").set_groups_expanded(expanded);
        self.state.changed();
    }

    fn active_tracks(&self) -> impl Iterator<Item = (RowId, &[Self::Key])> {
        let session = self.session();
        session.keying_tracks.iter().map(|row| (RowId::Track(row), session.document.clips[session.clip].channels[row].keys.as_slice()))
    }
    fn time(key: &Self::Key) -> f32 { key.time }

    fn clear_selection(&mut self) {
        self.state.current_mut().expect("已核对当前片段").selected.0.clear();
    }

    fn update_selection(&mut self, track: usize, update: impl FnOnce(&mut KeySelection, usize)) {
        update(&mut self.state.current_mut().expect("已核对当前片段").selected, track);
    }

    fn selection_changed(&mut self, key: Option<(usize, usize)>) {
        if let Some((track, index)) = key {
            let session = self.state.current_mut().expect("已核对当前片段");
            let Some(channel) = session.document.clips[session.clip].channels.get(track) else { return; };
            session.keying_tracks.focus(&mut session.channel, Some(track));
            session.selected_node = Some(channel.node);
            session.key = Some(index).filter(|&i| session.selected.contains(track, channel.keys[i].time));
        } else {
            self.state.current_mut().expect("已核对当前片段").key = None;
        }
        self.state.playing = false;
        self.state.changed();
        if key.is_some() && let Some(tree) = self.tree.as_deref_mut() { tree.inspect_animation_node(self.state); }
    }

    fn select_row(&mut self, row: RowId, disclosure: bool, additive: bool) {
        if self.state.mix_preview().is_some() { return; }
        choose_row(self.state, row, disclosure, additive);
        if !disclosure && let Some(tree) = self.tree.as_deref_mut() { tree.inspect_animation_node(self.state); }
    }

    fn shortcut(&mut self, action: feathrise_editor_core::EditorShortcutAction) {
        // 中央文档的保存和历史交给顶栏，保留发起命令时的来源。
        self.state.timeline_document_command = Some((self.state.source_revision(), action));
    }

    fn move_keys(&mut self, delta: f32) {
        let session = self.session();
        self.state.pending = Some(PendingAction::Command(super::editing::Command::Move {
            clip: session.clip, selection: session.selected.clone(), delta,
        }));
    }

    fn edit(&mut self, action: Action) {
        if let Some(action) = domain_action(action) { super::control::action(self.state, action); }
    }
}

pub(super) fn toggle_playback(state: &mut AnimationEditorState) {
    if state.mix_preview().is_some() || state.current().is_some_and(|s| s.clip < s.metadata.durations.len()) {
        panel::toggle_playback(&mut GlbTimeline { state, tree: None });
    }
}

pub(super) fn apply(
    binding: Res<InputBinding>, mut state: ResMut<AnimationEditorState>, mut tree: Option<ResMut<GlbTreeSelection>>,
    panels: Query<(&Host, &PanelState)>, management: Option<ResMut<super::clip_management::ClipManagement>>,
) {
    if state.timeline_document_command.is_some() {
        state.timeline_document_command = None;
    }
    let Some((_, panel)) = panels.iter().find(|(host, panel)| **host == Host::Animation && panel.identity == Some(binding.generation)) else {
        state.timeline_held = false;
        return;
    };
    state.wheel_owned |= panel.wheel_owned;
    state.mouse_owned |= panel.mouse_owned;
    state.timeline_held = panel.held;
    if !super::quality::repair::active(&state) && state.current().is_some_and(|s| binding.matches(&state, s)) {
        if let Some(mut management) = management && events::select(&mut state, panel, &mut management) {
            return;
        }
        panel.apply(&mut GlbTimeline { state: &mut state, tree: tree.as_deref_mut() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{move_pointer, pointer_button, set_track_hover};
    use bevy::ui::RelativeCursorPosition;
    use feathrise_editor_ui::animation_timeline::{self, panel::{self, PanelInput}};
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    fn fixture(row: Option<usize>) -> (App, Entity) {
        let (mut app, _, _) = super::super::editor_tests::app_context();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<InputBinding>()
            .add_plugins(animation_timeline::TimelineDockInputPlugin)
            .add_systems(Update, prepare.in_set(animation_timeline::TimelineViewInputSet::Prepare))
            .add_systems(Update, apply.in_set(animation_timeline::TimelineViewInputSet::Apply))
            .add_systems(PostUpdate, |panels: Query<&PanelState>, mut guard: ResMut<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>| {
                guard.advance(panels.iter().any(|panel| panel.mouse_owned), false, false);
            });
        app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
        app.world_mut()
            .resource_mut::<AnimationEditorState>()
            .current_mut()
            .unwrap()
            .window_span = 2.0;
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 1;
        // 首键的可拾取部分位于节点内部，实际 UI 命中排除轨道边界线。
        let entity = crate::test_support::spawn_timeline_track(&mut app, row, Vec2::new(-0.499, 0.0));
        app.update(); // 首帧投影公共轨道的片段与行身份。
        (app, entity)
    }
    fn cursor(app: &mut App, entity: Entity, x: f32, y: f32) {
        move_pointer(app, entity, Vec2::new(x, y));
    }

    fn click(app: &mut App, lane: Entity, action: Action) {
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let entity = crate::test_support::action_button(app.world_mut(), root, action);
        app.update();
        app.world_mut().entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
        app.update();
        app.world_mut().despawn(entity);
    }

    fn window(app: &mut App) -> Entity {
        let world = app.world_mut();
        let mut query = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>();
        query.single(world).unwrap()
    }

    fn over_channels(app: &mut App) {
        let world = app.world_mut();
        let mut query = world.query_filtered::<&mut RelativeCursorPosition, With<animation_timeline::Channels>>();
        query.single_mut(world).unwrap().cursor_over = true;
    }

    #[test]
    fn rig_parent_groups_flat_bones_without_creating_tracks_or_filtering_selection() {
        let mut document = super::super::data::tests::test_scene(&serde_json::json!({
            "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,4]}],
            "nodes":[{"name":"Player","children":[1]}, {"name":"Hips","children":[2]},
                {"name":"Spine","children":[3]}, {"name":"Spine1"}, {"name":"Cube"}],
            "skins":[{"joints":[1,2,3]}]
        }));
        let mut clip = document.create_clip().unwrap();
        clip.channels.retain(|channel| channel.node == 1 && channel.path == "translation");
        let mut object = clip.channels[0].clone();
        object.node = 4;
        clip.channels.push(object);
        document.clips.push(clip);
        let mut session = Session::new(document);
        session.page_size = 12;
        session.position = 0.5;
        let rows = project_rows(&session, EditorLocale::Chinese, None);
        assert_eq!(rows.iter().map(|r| (r.label.as_str(), r.nested)).collect::<Vec<_>>(), [
            ("Player", false), ("Hips", true), ("位置", true), ("Spine", true), ("Spine1", true),
            ("Cube", false), ("位置", false),
        ]);
        assert!(rows[0].selectable && rows[0].expanded == Some(true));
        assert_eq!(rows[3].expanded, None);
        session.select_channel_row(0, None);
        assert_eq!((session.selected_node, session.channel), (Some(0), None));
        session.toggle_group(1);
        session.toggle_group(0);
        assert_eq!(session.tree_len(), 3);
        session.select_node(3);
        let rows = project_rows(&session, EditorLocale::Chinese, None);
        assert_eq!(rows.len(), 6);
        assert_eq!((rows[0].expanded, rows[1].expanded), (Some(true), Some(false)));
        assert!(rows[3].selected && rows[3].label == "Spine1");
        assert_eq!(session.position, 0.5);
        assert_eq!(session.document.clips[0].channels.len(), 2);
        assert!(!session.dirty());
    }

    #[test]
    fn root_joint_without_object_has_a_foldable_display_group_only() {
        let mut document = super::super::data::tests::test_scene(&serde_json::json!({
            "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Root","children":[1]}, {"name":"Arm"}], "skins":[{"joints":[0,1]}]
        }));
        document.clips.push(document.create_clip().unwrap());
        let mut session = Session::new(document);
        let rows = project_rows(&session, EditorLocale::Chinese, None);
        assert_eq!(rows[0].label, "骨骼");
        assert!(!rows[0].selectable && rows[1].selectable && rows[1].nested);
        let RowId::Group(header) = rows[0].id else { panic!() };
        session.toggle_group(header);
        assert_eq!(session.tree_len(), 1);
        assert_eq!(project_rows(&session, EditorLocale::English, None)[0].label, "Bones");
        session.select_node(0);
        assert_eq!(session.selected_node, Some(0));
        assert!(session.tree_len() > 1);
    }

    #[test]
    fn insert_label_follows_the_selected_channel_and_locale() {
        let (mut app, lane) = fixture(Some(0));
        let panel = app.world().get::<ChildOf>(lane).unwrap().parent();
        for (track, locale, target, insert) in [
            (0, EditorLocale::Chinese, "位置 / 骨架", "插入位置键"),
            (1, EditorLocale::Chinese, "缩放 / 骨骼", "插入缩放键"),
            (1, EditorLocale::English, "Scale / 骨骼", "Insert Scale Key"),
        ] {
            app.insert_resource(locale);
            choose_row(&mut app.world_mut().resource_mut::<AnimationEditorState>(), RowId::Track(track), false, false);
            app.update();
            let active = app.world().get::<PanelState>(panel).unwrap().active_channel.as_ref().unwrap();
            assert_eq!((active.0.as_str(), active.1.as_str()), (target, insert));
        }
        // 基础加载夹具的 weights 通道故意缺少网格，解析会跳过该通道。单独验证有效权重轨道的文案。
        assert_eq!(active_channel_labels("表情", ["weights"], EditorLocale::Chinese),
            Some(("形态键 / 表情".into(), "插入权重键".into())));
    }

    #[test]
    fn workspace_commands_use_the_live_clock_and_ignore_invalid_values() {
        use panel::Command;
        let (mut app, lane) = fixture(Some(0));
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let identity = app.world().get::<PanelState>(root).unwrap().identity.unwrap();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.seek(2.0);
        let (fps, speed) = (state.fps, state.speed);
        for command in [Command::SetFps(0), Command::SetSpeed(f32::NAN), Command::Seek(f32::INFINITY),
            Command::MoveKeys(f32::NAN), Command::Action(Action::Play)] {
            app.world_mut().write_message(PanelInput { host: Host::Animation, identity, command });
        }
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.fps, state.speed, state.position(), state.playing), (fps, speed, 0.0, true));
        assert!(state.pending.is_none());
        app.world_mut().resource_mut::<AnimationEditorState>().seek(0.26);
        click(&mut app, lane, Action::Play);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.playing && !state.current().unwrap().dirty());
        assert_eq!(state.position(), 8.0 / 30.0);
    }

    #[test]
    fn switching_workspace_keeps_the_pose_frame_view_and_open_timeline_in_the_file_session() {
        use feathrise_editor_core::PresetWorkspaceTab::{AssetPreview, Scene};
        let (mut app, _, _) = super::super::editor_tests::app_context();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sync_animation_scope(AssetPreview, true, false);
        state.seek(0.5);
        let session = state.current_mut().unwrap();
        session.window_start = 0.2;
        session.set_pose(0, Transform::from_xyz(2.0, 0.0, 0.0), super::super::types::PoseProperty::Translation);
        let pose = session.pose.clone();
        assert!(pose.is_some());
        state.sync_animation_scope(Scene, true, false);
        state.sync_animation_scope(AssetPreview, true, false);
        let session = state.current().unwrap();
        assert!(session.timeline_open && session.pose == pose);
        assert_eq!((session.position, session.window_start), (0.5, 0.2));
        assert!(!state.editable(), "重新激活文件时保留草稿，仍需确认编辑权限");
    }

    #[test]
    fn switching_the_shared_panel_invalidates_the_previous_document_input() {
        use feathrise_editor_animation_model::assembly::SceneTimelineHost;
        let (mut app, lane) = fixture(Some(0));
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let old = app.world().get::<PanelState>(root).unwrap().identity.unwrap();
        assert_eq!(old % 2, 0);
        let scene = old | 1;
        app.insert_resource(SceneTimelineHost { open: true, identity: Some(scene), ..default() });
        app.world_mut().get_mut::<PanelState>(root).unwrap().identity = Some(scene);
        let stale_play = |identity| PanelInput { host: Host::Animation, identity, command: panel::Command::Action(Action::Play) };
        app.world_mut().write_message(stale_play(old));
        app.update();
        assert_eq!(app.world().get::<PanelState>(root).unwrap().identity, Some(scene));
        assert!(!app.world().resource::<AnimationEditorState>().playing);
        app.world_mut().resource_mut::<SceneTimelineHost>().open = false;
        app.world_mut().write_message(stale_play(scene));
        app.update();
        let new = app.world().get::<PanelState>(root).unwrap().identity.unwrap();
        assert!(new != old && new != scene);
        assert!(!app.world().resource::<AnimationEditorState>().playing);
        click(&mut app, lane, Action::Play);
        assert!(app.world().resource::<AnimationEditorState>().playing);
    }

    #[test]
    fn all_group_buttons_preserve_channel_keys_and_time_range() {
        let (mut app, lane) = fixture(Some(0));
        click(&mut app, lane, Action::NextKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        let full = session.tree_len();
        let selected = (session.selected_node, session.channel, session.key, session.selected.clone());
        let time = (session.position, session.window_start, session.window_span);
        for action in [Action::CollapseAll, Action::ExpandAll] {
            click(&mut app, lane, action);
            let session = app.world().resource::<AnimationEditorState>().current().unwrap();
            assert_eq!(session.tree_len() == full, action == Action::ExpandAll);
            assert_eq!(session.page, 0);
            assert_eq!((session.selected_node, session.channel, session.key, session.selected.clone()), selected);
            assert_eq!((session.position, session.window_start, session.window_span), time);
            assert!(!session.dirty());
        }
    }

    #[test]
    fn zoom_and_fit_buttons_apply_to_the_glb_viewport() {
        let (mut app, lane) = fixture(Some(0));
        click(&mut app, lane, Action::ZoomIn);
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_span < 2.0);
        click(&mut app, lane, Action::Fit);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
    }

    #[test]
    fn frame_rate_and_speed_buttons_update_the_current_glb_session() {
        let (mut app, lane) = fixture(Some(0));
        click(&mut app, lane, Action::Fps);
        click(&mut app, lane, Action::Speed);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.fps, state.speed), (60, 2.0));
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn ctrl_row_clicks_navigate_all_selected_tracks_and_stop_at_a_different_node() {
        let (mut app, lane) = fixture(Some(0));
        let panel = app.world().get::<ChildOf>(lane).unwrap().parent();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let mut document = (*state.current().unwrap().document).clone();
        let channels = &mut document.clips[0].channels;
        let mut scale = channels[1].clone();
        scale.node = channels[0].node;
        scale.keys.truncate(1);
        scale.keys[0].time = 0.5;
        let second = channels.len();
        channels.push(scale);
        let session = state.current_mut().unwrap();
        session.document = Arc::new(document);
        session.metadata = super::super::resources::Metadata::new(&session.document);
        state.changed();
        app.update();

        let identity = app.world().get::<PanelState>(panel).unwrap().identity.unwrap();
        let select = |app: &mut App, row, additive| {
            app.world_mut().write_message(PanelInput {
                host: Host::Animation, identity,
                command: panel::Command::SelectRow { row: RowId::Track(row), disclosure: false, additive },
            });
            app.update();
        };
        select(&mut app, 0, false);
        select(&mut app, second, true);
        click(&mut app, lane, Action::NextKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.channel, session.position), (Some(second), 0.5));
        assert!(session.keying_tracks.iter().eq([0, second]));
        click(&mut app, lane, Action::PreviousKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.channel, session.position), (Some(0), 0.0));
        assert!(session.keying_tracks.iter().eq([0, second]));
        select(&mut app, 1, true);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert!(session.keying_tracks.iter().eq([1]));
        assert!(!session.dirty());
    }

    #[test]
    fn adjacent_key_buttons_follow_the_playhead_and_reveal_the_current_track() {
        let (mut app, lane) = fixture(Some(0));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            session.channel = Some(0);
            session.key = None;
            session.position = 0.25;
            session.window_span = 0.5;
        }
        click(&mut app, lane, Action::NextKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.key, session.position), (Some(1), 2.0));
        assert!(session.selected.contains(0, 2.0) && session.window_start > 0.0);
        click(&mut app, lane, Action::PreviousKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.key, session.position, session.window_start), (Some(0), 0.0, 0.0));
        assert!(session.selected.contains(0, 0.0) && !session.dirty());
    }

    #[test]
    fn wheel_moves_channel_rows_without_zoom_and_ctrl_wheel_still_zooms() {
        let (mut app, _) = fixture(Some(0));
        let window = window(&mut app);
        over_channels(&mut app);
        let wheel = |app: &mut App, y| {
            app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
                unit: MouseScrollUnit::Line, x: 0.0, y, window,
                phase: bevy::input::touch::TouchPhase::Moved,
            });
            app.update();
        };
        wheel(&mut app, -1.0);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert!(session.page > 1);
        assert_eq!((session.window_start, session.window_span), (0.0, 2.0));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        wheel(&mut app, 1.0);
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_span < 2.0);
    }

    #[test]
    fn horizontal_pan_can_reach_beyond_the_clip_and_fit_returns_to_it() {
        let (mut app, track) = fixture(None);
        let window = window(&mut app);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: -50.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        assert!((app.world().resource::<AnimationEditorState>().current().unwrap().window_start - 10.0).abs() < 1e-5);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        cursor(&mut app, track, 0.0, 0.0);
        pointer_button(&mut app, track, true);
        app.update();
        assert!((app.world().resource::<AnimationEditorState>().position() - 11.0).abs() < 1e-5);
        pointer_button(&mut app, track, false);
        app.update();
        app.update();
        click(&mut app, track, Action::Fit);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
    }

    #[test]
    fn middle_pan_keeps_capturing_multiple_frames_until_release() {
        let (mut app, track) = fixture(None);
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().window_start = 1.0;
        cursor(&mut app, track, 0.0, 0.0);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        let revision = app.world().resource::<AnimationEditorState>().revision;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        for (x, expected) in [(-0.1, 1.2), (-0.25, 1.5), (-0.4, 1.8)] {
            cursor(&mut app, track, x, 0.0);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.pending.is_none());
            assert_eq!(state.revision, revision);
            assert!((state.current().unwrap().window_start - expected).abs() < 1e-5);
        }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Middle);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.timeline_held && state.pending.is_none());
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn channel_name_column_accepts_zoom_and_horizontal_pan() {
        let (mut app, track) = fixture(Some(0));
        set_track_hover(&mut app, track, false);
        over_channels(&mut app);
        let window = window(&mut app);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: 1.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        let before = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert!(before.span < 2.0 && before.start > 0.0);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: -1.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        let after = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert!(after.start > before.start);
        assert_eq!(after.span, before.span);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Home);
        app.update();
        let view = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert_eq!((view.start, view.span), (0.0, 2.0));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Home);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().owns_mouse());
        cursor(&mut app, track, -0.75, 0.0);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_start > 0.0);
    }

    #[test]
    fn paging_uses_the_actual_channel_viewport_height() {
        let (mut app, lane) = fixture(None);
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 0;
        click(&mut app, lane, Action::NextPage);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().page, 2);
        click(&mut app, lane, Action::PreviousPage);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().page, 0);
    }

    #[test]
    fn animation_events_track_selects_the_range_without_dragging_bone_keys() {
        use crate::{clip_management::ClipManagement, data::AnimationEventMarker, resources::Metadata};
        let (mut app, lane) = fixture(Some(0));
        app.init_resource::<ClipManagement>();
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            let item = |name: &str, start, end| AnimationEventMarker { name: name.into(), start, end, params: default() };
            Arc::make_mut(&mut session.document).clips[0].events =
                [item("脚步", 1.75, None), item("蓄力", 0.5, Some(1.5))].into();
            session.metadata = Metadata::new(&session.document);
            session.page = 0;
        }
        app.update();
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let panel = app.world().get::<PanelState>(root).unwrap();
        assert_eq!(panel.rows[0].id, RowId::Events);
        let keys = panel.rows[0].keys.as_ref().unwrap();
        assert_eq!(keys.style(0).unwrap().label, "蓄力");
        assert_eq!(keys.style(1).unwrap().label, "脚步");
        assert_eq!(keys.end(0), 1.5);
        cursor(&mut app, lane, 0., 0.);
        pointer_button(&mut app, lane, true);
        app.update();
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().position, 0.5);
        cursor(&mut app, lane, 0.25, 0.);
        pointer_button(&mut app, lane, false);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().position, 0.5);
        assert!(state.pending.is_none());
    }

    #[test]
    fn selecting_another_bones_key_updates_the_pose_target() {
        // 根网格的位移、颜色、粗糙度占三行，下一行是子骨骼分组，再下一行才是其缩放轨。
        let child_row = 4;
        let (mut app, track) = fixture(Some(child_row));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            assert_eq!(session.visible_channels()[child_row], Some(1));
            session.selected_node = Some(0);
        }
        pointer_button(&mut app, track, true);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.selected_node, session.channel, session.key), (Some(1), Some(1), Some(0)));
        assert!(state.timeline_held);
        assert!(app.world().get::<panel::Lane>(track).is_some());
    }

    #[test]
    fn group_row_blank_space_starts_a_box_selection() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 0;
        app.update();
        pointer_button(&mut app, track, true);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.timeline_held);
    }

    #[test]
    fn losing_window_focus_releases_the_gesture_and_keeps_the_current_clip_visible() {
        let (mut app, lane) = fixture(Some(0));
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let identity = app.world().get::<PanelState>(root).unwrap().identity;
        pointer_button(&mut app, lane, true);
        app.update();
        let window = window(&mut app);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        let panel = app.world().get::<PanelState>(root).unwrap();
        assert!(identity.is_some() && panel.identity == identity && !panel.rows.is_empty());
        assert!(!panel.held && !panel.can_start);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
    }

    #[test]
    fn direct_read_only_clip_can_copy_an_existing_selection() {
        let (mut app, _) = fixture(Some(0));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.exit_animation_edit();
            state.current_mut().unwrap().selected = KeySelection::single(0, 0.0);
        }
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyC);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(state.pending, Some(PendingAction::Command(super::super::editing::Command::Copy { .. }))));
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn read_only_track_scrubs_and_consumes_edit_shortcuts() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
        pointer_button(&mut app, track, true);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().timeline_held);
        cursor(&mut app, track, -0.25, 0.0);
        pointer_button(&mut app, track, false);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Delete);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.position(), 0.5);
        assert!(state.pending.is_none() && !state.current().unwrap().dirty());
        // 时间轴占用的删除按键不能在只读时误传给场景。
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Delete));
    }

    #[test]
    fn exiting_edit_or_switching_to_weights_cancels_key_move_before_release() {
        for weights in [false, true] {
            let (mut app, track) = fixture(Some(0));
            pointer_button(&mut app, track, true);
            app.update();
            cursor(&mut app, track, -0.25, 0.0);
            app.update();
            assert!(app.world().resource::<AnimationEditorState>().timeline_held);
            if weights {
                app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
            } else {
                app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
            }
            pointer_button(&mut app, track, false);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(!state.timeline_held && state.pending.is_none());
            assert!(!state.current().unwrap().dirty());
        }
    }

    #[test]
    fn real_drag_submits_once_on_release_and_escape_cancels() {
        let (mut app, track) = fixture(Some(0));
        pointer_button(&mut app, track, true);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().timeline_held);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        cursor(&mut app, track, -0.25, 0.);
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .pending
                .is_none()
        );
        pointer_button(&mut app, track, false);
        app.update();
        assert!(
            matches!(app.world().resource::<AnimationEditorState>().pending,Some(PendingAction::Command(super::super::editing::Command::Move {delta,..})) if (delta-0.5).abs()<1e-5)
        );
        let (mut app, track) = fixture(Some(0));
        pointer_button(&mut app, track, true);
        app.update();
        cursor(&mut app, track, 0.2, 0.);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.timeline_held);
        assert!(state.pending.is_none());
    }
    #[test]
    fn box_selection_and_scrub_are_distinct_and_shortcuts_require_hover() {
        let (mut app, track) = fixture(Some(0));
        cursor(&mut app, track, -0.4, 0.);
        pointer_button(&mut app, track, true);
        app.update();
        cursor(&mut app, track, 0.6, 0.);
        pointer_button(&mut app, track, false);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.current().unwrap().selected.0.is_empty());
        assert!(state.pending.is_none());
        assert_eq!(state.position(), 0.0);
        set_track_hover(&mut app, track, false);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Delete);
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .pending
                .is_none()
        );
        let (mut app, track) = fixture(None);
        cursor(&mut app, track, 0., 0.);
        pointer_button(&mut app, track, true);
        app.update();
        assert_eq!(
            app.world().resource::<AnimationEditorState>().position(),
            1.0
        );
        app.world_mut()
            .resource_mut::<AnimationHost>()
            .open = false;
        app.update();
        assert!(!app.world().resource::<AnimationEditorState>().timeline_held);
    }
}
