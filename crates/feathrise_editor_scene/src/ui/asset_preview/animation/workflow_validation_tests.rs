//! 真实原动画输入与公共释放门回归；连续动作等待静默，不通过改Session伪造选择。

use bevy::prelude::*;
use feathrise_editor_animation::{test_support::spawn_timeline_track, workflow_validation::input_ready};
use feathrise_editor_animation_model::resources::AnimationEditorState;
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, animation_timeline::panel::{Action, Button, Host, RowButton}};
use crate::resources::SceneEditorNumericScrubMouseGuard;
use crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard;

#[test]
fn next_key_waits_for_the_original_channel_button_release_gate_before_a_fresh_pulse() {
    let (mut app, _, _) = super::tests::app_context();
    app.init_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
        .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
    super::tests::install_controls(&mut app);
    let lane = spawn_timeline_track(&mut app, None, Vec2::ZERO);
    let world = app.world_mut();
    let root = world.get::<ChildOf>(lane).unwrap().parent();
    let button = || (Host::Animation, Node::default(), ChildOf(root), Visibility::Inherited,
        UiInteraction::None, BackgroundColor::default(), EditorButtonClick::default());
    let channel = world.spawn((button(), RowButton { slot: 1, row: None, disclosure: false })).id();
    let next = world.spawn((button(), Button(Action::NextKey))).id();
    app.update(); // 先绑定真实通道与片段，随后只投递控件点击。
    app.world_mut().entity_mut(channel).insert(EditorButtonClick::triggered());
    app.update();
    assert!(app.world().resource::<AnimationEditorState>().current().unwrap().key.is_none());
    assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    assert!(!input_ready(app.world()));

    // 紧邻的释放边沿会被原门消费，解除阻断后不会重放。
    app.world_mut().entity_mut(next).insert(EditorButtonClick::triggered());
    app.update();
    assert!(app.world().resource::<AnimationEditorState>().current().unwrap().key.is_none());
    assert!(input_ready(app.world()));
    app.world_mut().entity_mut(next).insert(EditorButtonClick::triggered());
    app.update();
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.channel, session.key), (Some(0), Some(1)));
    assert_eq!(session.position, session.document.clips[0].channels[0].keys[1].time);
    assert_eq!(session.cursor, 0, "定位关键帧不产生动画编辑历史");
}
