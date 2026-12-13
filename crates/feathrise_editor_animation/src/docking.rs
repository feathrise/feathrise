//! 中央 GLB 的原控件分流。属性跟随工程选择，时间轴与播放跟随中央文件。

use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_ui::EditorButtonClick;

use super::{
    components::AnimationPanel,
    resources::AnimationEditorState,
    timeline_dock::Body,
};
use feathrise_editor_animation_model::{
    assembly::{AnimationCreateClipMenu, SceneTimelineHost},
    host::AnimationHost,
    media::{AssetPreviewState, AssetPreviewWorkspace},
};

#[derive(Component, Clone, Copy, Default)]
pub struct InlineAnimationHost;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationPropertiesHost;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct FileModes;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipCreateButton;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipEditButton;

/// 打开时间轴后借用原来的编辑按钮，顶行始终预留同一块空间。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipEditHost;

/// 三组原位归还小预览。编辑和运输控件始终留在时间轴面板。
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum PropertySection {
    Clips,
    Binding,
    Pose,
}

#[derive(Component, Clone, Copy)]
pub(super) struct InlinePropertyHost(pub(super) PropertySection);

#[derive(Component, Clone, Copy, Default)]
pub(super) struct BindModelButton;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct BindModelStatus;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct BindModelHome;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct BindModelPropertiesHost;

pub fn properties_host() -> impl Scene {
    bsn! {
        AnimationPropertiesHost
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(3) }
        Children [FileModes @super::scene::mode_controls()-- @super::composition::scene()]
    }
}

pub fn binding_properties_host() -> impl Scene {
    bsn! {
        BindModelPropertiesHost
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center, column_gap: px(3), row_gap: px(3) }
    }
}

#[derive(SystemParam)]
pub(super) struct Context<'w> {
    scene: Option<Res<'w, SceneTimelineHost>>,
    management: Option<Res<'w, super::clip_management::ClipManagement>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    host: Option<Res<'w, AnimationHost>>,
    selection: Option<Res<'w, feathrise_editor_animation_model::request::GlbTreeSelection>>,
}

impl Context<'_> {
    pub(super) fn scene(&self) -> Option<&SceneTimelineHost> {
        self.scene.as_deref().filter(|scene| scene.open)
    }

    pub(super) fn scene_reference(&self) -> bool {
        self.media.as_ref().is_some_and(|media| media.scene_animation.is_some())
    }

    pub(super) fn central_glb(&self) -> Option<&str> {
        self.media.as_deref()?.animation_target(self.host.as_deref()?.tab).map(|(_, path)| path)
    }

    pub(super) fn timeline_visible(&self, state: &AnimationEditorState) -> bool {
        self.central_glb().is_some()
            && state.timeline_shown()
    }

    pub(super) fn weights_own_viewport(&self) -> bool {
        self.host.as_ref().is_some_and(|host| host.weights_own_viewport)
    }

    pub(super) fn geometry_owns_viewport(&self) -> bool {
        self.host.as_ref().is_some_and(|host| host.geometry_owns_viewport)
    }

    fn inspecting_item(&self, host: &AnimationHost) -> bool {
        host.selected_asset.as_deref().zip(self.selection.as_ref())
            .is_some_and(|(path, tree)| tree.properties_for(&host.asset_root, path).is_some())
    }

    pub(super) fn binding_candidate(&self, state: &AnimationEditorState) -> bool {
        let Some(host) = self.host.as_deref() else { return false; };
        state.visible() && !state.in_place_rig_preview() && !self.inspecting_item(host)
            && self.central_glb().zip(host.selected_asset.as_deref()).is_some_and(|(source, selected)| {
                source != selected
                    && std::path::Path::new(selected).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
            })
    }
}

pub(super) fn sync(
    mut commands: Commands,
    context: Context,
    editor: Res<AnimationHost>,
    state: Res<AnimationEditorState>,
    mut properties: Query<(Entity, &mut Node), With<AnimationPropertiesHost>>,
    mut inline: Query<(Entity, &mut Node), (With<InlineAnimationHost>, Without<AnimationPropertiesHost>)>,
    body: Query<Entity, With<Body>>,
    panel: Query<(Entity, &ChildOf), With<AnimationPanel>>,
    mut homes: Query<
        (Entity, &InlinePropertyHost, &mut Node),
        (Without<AnimationPropertiesHost>, Without<InlineAnimationHost>, Without<BindModelPropertiesHost>),
    >,
    sections: Query<(Entity, &PropertySection, &ChildOf)>,
    mut binding_properties: Query<
        (Entity, &mut Node),
        (With<BindModelPropertiesHost>, Without<AnimationPropertiesHost>, Without<InlineAnimationHost>),
    >,
    binding_home: Query<Entity, With<BindModelHome>>,
    mut binding_button: Query<(Entity, &ChildOf, Option<&mut EditorButtonClick>), With<BindModelButton>>,
    binding_status: Query<(Entity, &ChildOf), With<BindModelStatus>>,
    modes: (
        Query<(Entity, &mut Node), (With<FileModes>, Without<AnimationPropertiesHost>, Without<InlineAnimationHost>,
            Without<InlinePropertyHost>, Without<BindModelPropertiesHost>)>,
        Query<Entity, With<ClipEditHost>>,
        Query<(Entity, &ChildOf, &mut EditorButtonClick), (With<ClipEditButton>, Without<BindModelButton>, Without<ClipCreateButton>)>,
        Query<(Entity, &ChildOf, &mut EditorButtonClick), (With<ClipCreateButton>, Without<BindModelButton>)>,
        Query<Entity, With<AnimationCreateClipMenu>>,
        Query<Entity, With<super::clip_management::MenuList>>,
    ),
) {
    let (Ok((properties, mut host)), Ok((inline, mut home))) =
        (properties.single_mut(), inline.single_mut())
    else {
        return;
    };
    let glb = context.central_glb();
    let item = context.inspecting_item(&editor);
    let same_file = glb.is_some_and(|path| editor.selected_asset.as_deref() == Some(path));
    let (mut file_modes, playback, mut edit, mut create, menu, actions) = modes;
    if let Ok((file, mut node)) = file_modes.single_mut() {
        // 同一个“新建动画”在空场景标题、动作管理和文件菜单之间移动，移交时取消旧的按下。
        let create_target = if context.scene().is_some_and(|scene| scene.identity.is_none()) {
            playback.single().ok()
        } else if context.scene().is_some() || !state.in_place_rig_preview()
            && context.management.as_ref().is_some_and(|menu| menu.open())
        {
            actions.single().ok()
        } else if same_file && !item { menu.single().ok() } else { None }.unwrap_or(file);
        if let Ok((button, parent, mut click)) = create.single_mut() && create_target != parent.parent() {
            click.invalidate();
            commands.entity(create_target).insert_child(0, button);
        }
        let edit_slot = context.scene().map_or_else(|| context.timeline_visible(&state), |s| s.identity.is_some())
            .then(|| playback.single().ok()).flatten();
        let show_modes = !item && (create_target == file
            || edit_slot.is_none() && (state.can_edit_selected() || state.editing_animation()));
        let display = if show_modes { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        // 以时间轴可见性决定归属，切换骨骼、文件属性和编辑态都不能挪动播放控件。
        let target = edit_slot.unwrap_or(file);
        if let Ok((button, parent, mut click)) = edit.single_mut()
            && target != parent.parent() {
            click.invalidate();
            commands.entity(target).add_child(button);
        }
    }
    let display = if same_file { Display::Flex } else { Display::None };
    if host.display != display {
        host.display = display;
    }
    let docked = glb.is_some() || context.scene().is_some();
    let show_inline = !docked && state.visible()
        && context.preview.as_ref().is_none_or(|preview| !preview.sidebar_model_tools_hidden);
    let inline_display = if show_inline { Display::Flex } else { Display::None };
    if home.display != inline_display {
        home.display = inline_display;
    }
    let mut inline_targets = [None; 3];
    // 文件有绑定和新建操作。时间轴的活动骨骼与播放片段只在轨道内导航；
    // 唯有用外部动作预览当前模型时，来源片段的播放参数属于该模型的预览属性。
    let attached = |section| glb.is_some() && !item && match section {
        PropertySection::Binding => true,
        PropertySection::Clips => state.in_place_rig_preview(),
        PropertySection::Pose => false,
    };
    for (entity, marker, mut node) in &mut homes {
        inline_targets[marker.0 as usize] = Some(entity);
        let display = if attached(marker.0) { Display::None } else { Display::Flex };
        if node.display != display {
            node.display = display;
        }
    }
    // 明确右侧小组顺序，换宿主只改父子关系，不重建按钮或关键帧槽。
    for section in [PropertySection::Clips, PropertySection::Binding, PropertySection::Pose] {
        let target = if attached(section) { Some(properties) } else { inline_targets[section as usize] };
        if let Some(target) = target
            && let Some((entity, _, parent)) = sections.iter().find(|(_, group, _)| **group == section)
            && parent.parent() != target
        {
            commands.entity(entity).insert(ChildOf(target));
            if section == PropertySection::Clips {
                let in_properties = target == properties;
                commands.entity(entity).entry::<Node>().and_modify(move |mut node| {
                    node.grid_template_columns = super::scene::clip_columns(in_properties);
                });
            }
        }
    }
    if let Ok((entity, parent)) = panel.single() {
        let target = if docked { body.single().ok() } else { Some(inline) };
        if let Some(target) = target && parent.parent() != target {
            commands.entity(entity).insert(ChildOf(target));
        }
    }
    let (Ok((binding_properties, mut binding_host)), Ok(binding_home), Ok((button, parent, click))) =
        (binding_properties.single_mut(), binding_home.single(), binding_button.single_mut())
    else {
        return;
    };
    let borrowed = context.binding_candidate(&state);
    let display = if borrowed { Display::Flex } else { Display::None };
    if binding_host.display != display {
        binding_host.display = display;
    }
    let target = if borrowed { binding_properties } else { binding_home };
    if parent.parent() != target {
        // 属性随选择更新时只借原绑定入口。回到动作资产或收起中央标签时原位归还。
        if let Some(mut click) = click {
            click.invalidate();
        }
        commands.entity(target).insert_child(0, button);
    }
    if let Ok((entity, parent)) = binding_status.single()
        && parent.parent() != target
    {
        // 兼容性失败仍在按钮旁回显，使用同一份结果文字。
        commands.entity(entity).insert(ChildOf(target));
    }
}

#[cfg(feature = "validation")]
pub fn properties_panel_visible(world: &mut World) -> bool {
    world
        .query::<(&PropertySection, &ChildOf, &ComputedNode)>()
        .iter(world)
        .any(|(section, parent, node)| {
            *section == PropertySection::Clips && node.size().min_element() > 1.0
                && world.get::<AnimationPropertiesHost>(parent.parent()).is_some()
        })
}

#[cfg(feature = "validation")]
pub struct ProjectClipProperties {
    pub label: String,
    pub parameters: String,
    pub title_width: f32,
    pub section_width: f32,
    pub title_lines: u32,
}

#[cfg(feature = "validation")]
pub fn project_clip_properties(world: &mut World) -> Option<ProjectClipProperties> {
    use super::components::AnimationLabel;
    use bevy::text::TextLayoutInfo;
    if !properties_panel_visible(world) {
        return None;
    }
    let mut clip = None;
    let mut parameters = None;
    for (label, text, node, visible, layout, parent) in world
        .query::<(&AnimationLabel, &Text, &ComputedNode, &InheritedVisibility, &TextLayoutInfo, &ChildOf)>()
        .iter(world)
    {
        if !visible.get() || node.size().min_element() <= 1.0 {
            continue;
        }
        match label {
            AnimationLabel::Clip => {
                let section = world.get::<ComputedNode>(parent.parent())?;
                let lines = layout.glyphs.iter().map(|glyph| glyph.line_index).max()? + 1;
                clip = Some((text.as_str().to_owned(), node.size().x, section.size().x, lines));
            }
            AnimationLabel::ClipParameters => parameters = Some(text.as_str().to_owned()),
            _ => (),
        }
    }
    let (label, title_width, section_width, title_lines) = clip?;
    Some(ProjectClipProperties { label, parameters: parameters?, title_width, section_width, title_lines })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{data::tests::test_document, resources::Session};
    use feathrise_editor_animation_model::media::{AssetPreviewModelTarget, ExpandedAssetPreview};
    use feathrise_editor_core::PresetWorkspaceTab;

    #[test]
    fn other_model_properties_borrow_only_the_existing_bind_button_and_return_it_in_place() {
        let mut app = App::new();
        app.insert_resource(AnimationHost {
                selected_asset: Some("动画.glb".into()),
                ..default()
            })
            .insert_resource(AssetPreviewWorkspace {
                expanded: Some(ExpandedAssetPreview {
                    id: 1,
                    path: "动画.glb".into(),
                    return_tab: PresetWorkspaceTab::Scene,
                    view: default(),
                    image: default(), framed: false,
                    target: AssetPreviewModelTarget::Scene0,
                    audio_position: 0.0,
                }),
                ..default()
            })
            .init_resource::<AnimationEditorState>()
            .add_systems(Update, sync);
        let world = app.world_mut();
        world.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
        let source = std::path::PathBuf::from("动画.glb");
        let mut animation = world.resource_mut::<AnimationEditorState>();
        animation.active = Some(source.clone());
        animation.sessions.insert(source, Session::new(test_document()));
        animation.visible = true;
        let inline = world.spawn((InlineAnimationHost, Node::default())).id();
        let timeline = world.spawn(Body).id();
        let properties = world.spawn((AnimationPropertiesHost, Node::default())).id();
        let modes = world.spawn((FileModes, Node::default(), ChildOf(properties))).id();
        let create = world.spawn((ClipCreateButton, ChildOf(modes), EditorButtonClick::triggered())).id();
        let menu = world.spawn((AnimationCreateClipMenu, Node::default())).id();
        let empty = world.spawn(ClipEditHost).id();
        let actions = world.spawn(super::super::clip_management::MenuList).id();
        let binding_properties = world.spawn((BindModelPropertiesHost, Node::default())).id();
        let panel = world.spawn((AnimationPanel, ChildOf(inline))).id();
        let clips_home = world.spawn((InlinePropertyHost(PropertySection::Clips), Node::default(), ChildOf(panel))).id();
        let clips = world.spawn((PropertySection::Clips, ChildOf(clips_home))).id();
        let binding_home = world.spawn((InlinePropertyHost(PropertySection::Binding), Node::default(), ChildOf(panel))).id();
        let home = world.spawn((BindModelHome, PropertySection::Binding, ChildOf(binding_home))).id();
        let button = world.spawn((BindModelButton, ChildOf(home), EditorButtonClick::default())).id();
        let sibling = world.spawn(ChildOf(home)).id();
        let status = world.spawn((BindModelStatus, ChildOf(home))).id();
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<ChildOf>(panel).unwrap().parent(), timeline);
        assert_eq!(world.get::<ChildOf>(clips).unwrap().parent(), clips_home);
        assert_eq!(world.get::<ChildOf>(button).unwrap().parent(), home);
        assert_eq!(world.get::<ChildOf>(create).unwrap().parent(), menu);
        assert!(!world.get::<EditorButtonClick>(create).unwrap().is_clicked());
        assert_eq!(world.get::<Node>(modes).unwrap().display, Display::None);
        assert!(world.resource_mut::<AnimationEditorState>().select_current_clip());
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<Node>(modes).unwrap().display, Display::Flex);
        world.resource_mut::<AnimationHost>().selected_asset = Some("角色.GLB".into());
        world.entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<ChildOf>(panel).unwrap().parent(), timeline);
        assert_eq!(world.get::<Node>(properties).unwrap().display, Display::None);
        assert_eq!(world.get::<Node>(binding_properties).unwrap().display, Display::Flex);
        assert_eq!(world.get::<ChildOf>(create).unwrap().parent(), modes);
        assert_eq!(world.get::<ChildOf>(button).unwrap().parent(), binding_properties);
        assert_eq!(world.get::<ChildOf>(status).unwrap().parent(), binding_properties);
        assert!(!world.get::<EditorButtonClick>(button).unwrap().is_clicked());
        assert_eq!(world.get::<ChildOf>(sibling).unwrap().parent(), home);
        world.resource_mut::<AnimationHost>().selected_asset = Some("图片.png".into());
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<Node>(binding_properties).unwrap().display, Display::None);
        assert_eq!(world.get::<Children>(home).unwrap().first().copied(), Some(button));
        assert_eq!(world.get::<Children>(home).unwrap().last().copied(), Some(status));
        world.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::Scene;
        app.update();
        let world = app.world();
        assert_eq!(world.get::<ChildOf>(panel).unwrap().parent(), inline);
        assert_eq!(world.get::<Node>(inline).unwrap().display, Display::Flex);
        assert_eq!(world.get::<ChildOf>(button).unwrap().parent(), home);
        assert_eq!(world.get::<ChildOf>(home).unwrap().parent(), binding_home);
        assert_eq!(world.get::<ChildOf>(clips).unwrap().parent(), clips_home);

        // 空场景在标题直接创建，已有片段时把同一个按钮放进动作管理。
        app.insert_resource(SceneTimelineHost { open: true, can_create: true, ..default() });
        app.update();
        assert_eq!(app.world().get::<ChildOf>(create).unwrap().parent(), empty);
        app.world_mut().resource_mut::<SceneTimelineHost>().identity = Some(3);
        app.update();
        assert_eq!(app.world().get::<ChildOf>(create).unwrap().parent(), actions);
        app.world_mut().resource_mut::<SceneTimelineHost>().open = false;

        // 暂无动作的中央 GLB 仍需独立的模式入口，供首次新建动作。
        let world = app.world_mut();
        let mut host = world.resource_mut::<AnimationHost>();
        host.tab = PresetWorkspaceTab::AssetPreview;
        host.selected_asset = Some("动画.glb".into());
        world.resource_mut::<AnimationEditorState>().active = None;
        app.update();
        assert_eq!(app.world().get::<Node>(properties).unwrap().display, Display::Flex);
    }
}
