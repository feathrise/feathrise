//! 复用材质面板的树行、跨签悬停和实际文档队列，覆盖只有纹理的资源库。

use super::{material_tests::*, *};
use crate::{
    data::{ContentItem, MaterialSlot, tests::{TemporaryDirectory, copied_objects::weapons}},
    editor_tests::run_until_idle,
};
use feathrise_editor_animation_model::{host::AnimationHost, request::GlbContentDropTarget};
use serde_json::json;
use std::fs;

const TEXTURE: ContentItem = ContentItem { kind: ContentKind::Texture, id: 1 };

fn fixture() -> (TemporaryDirectory, App) {
    slot_fixture(json!({}))
}

fn drag_to_target(app: &mut App) {
    drag_from_library(app, TEXTURE);
    let panel = app.world().resource::<State>();
    let selection = app.world().resource::<GlbTreeSelection>();
    assert_eq!(selection.single_item(), Some(ContentItem { kind: ContentKind::Node, id: ROOF.node }));
    assert_eq!(selection.path, panel.path);
    assert!(panel.slots_open && panel.slot_page == 1 && panel.active_slot == Some(ROOF.primitive));
}

fn channel_control(app: &mut App, button: Button) -> Entity {
    point(app, (
        button, Node { display: Display::None, ..default() },
        BackgroundColor::default(), EditorButtonClick::default(),
    ))
}

fn hover_channel(app: &mut App, row: usize, channel: TextureSlot) -> Entity {
    let button = Button::Texture(row, channel);
    let hit = channel_control(app, button);
    app.update();
    assert!(app.world().resource::<State>().slot_hover == Some(button));
    assert_eq!(app.world().get::<Node>(hit).unwrap().display, Display::Flex);
    #[cfg(feature = "validation")]
    assert_eq!(original_button(app.world_mut(), "hovered-slot"), Some(hit));
    hit
}

#[test]
fn a_texture_from_the_same_file_neither_reveals_channels_nor_uses_a_stale_hit() {
    let (_temp, mut app) = fixture();
    let hit = channel_control(&mut app, Button::Texture(1, TextureSlot::Normal));
    // 即使上一轮控件仍有尺寸和指针命中，同文件纹理也不能沿用这次落点。
    app.world_mut().get_mut::<Node>(hit).unwrap().display = Display::Flex;
    press_row(&mut app, TEXTURE);
    let panel = app.world().resource::<State>();
    assert!(panel.slots_open && panel.slot_hover.is_none());
    assert_eq!(app.world().get::<Node>(hit).unwrap().display, Display::None);
    release(&mut app, hit);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert!(!session.dirty() && session.history.is_empty());
    assert_eq!(session.document.slot_material(ROOF), Some(Some(0)));
}

#[test]
fn five_channel_drops_follow_the_hit_row_across_tabs_and_use_material_history() {
    let (_temp, mut app) = fixture();
    let slots = [
        (TextureSlot::BaseColor, "/pbrMetallicRoughness/baseColorTexture/index"),
        (TextureSlot::Normal, "/normalTexture/index"),
        (TextureSlot::MetallicRoughness, "/pbrMetallicRoughness/metallicRoughnessTexture/index"),
        (TextureSlot::Occlusion, "/occlusionTexture/index"),
        (TextureSlot::Emissive, "/emissiveTexture/index"),
    ];
    for (i, &(channel, _)) in slots.iter().enumerate() {
        drag_to_target(&mut app);
        let hit = hover_channel(&mut app, 1, channel);
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor, session.history.len()), (i + 1, i + 1), "{}", state.status);
        assert!(session.material_action(&PendingAction::Undo));
        let doc = &session.document;
        let material = doc.slot_material(ROOF).unwrap().unwrap();
        let file = doc.source_structure().json();
        // 每次跨文件复制各自产生一张纹理，不能改写先前选中的其他通道。
        for (prior, &(_, field)) in slots[..=i].iter().enumerate() {
            assert_eq!(file["materials"][material].pointer(field), Some(&json!(2 + prior)));
        }
        assert_eq!(file["textures"][2 + i]["name"], "屋顶");
        assert_eq!(doc.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
        assert_eq!(doc.slot_material(MaterialSlot { primitive: 1, ..ROOF }), Some(Some(0)));
        assert!(state.sessions.values().all(|s| s.dirty() == std::ptr::eq(s, session)));
    }
    for (button, cursor) in [(Button::Undo, 4), (Button::Redo, 5)] {
        click(&mut app, button);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.cursor, session.history.len()), (cursor, 5));
        assert_eq!(session.document.content_count(ContentKind::Texture), 2 + cursor);
    }
}

#[test]
fn a_shared_animated_material_rejects_the_texture_drop_without_a_history_entry() {
    let (temp, mut app) = setup(json!({}), |file, probe| {
        // 0、1 秒两个颜色键驱动共用材质。若只给屋顶复制材质，原指针将无法再驱动它。
        let bin = probe.bin.as_mut().unwrap().to_mut();
        let offset = bin.len();
        bin.extend([0_f32, 1., 1., 1., 1., 1., 0., 1., 1., 1.].into_iter().flat_map(f32::to_le_bytes));
        file["buffers"][0]["byteLength"] = json!(bin.len());
        let views = file["bufferViews"].as_array_mut().unwrap();
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bin.len()-offset}));
        let accessors = file["accessors"].as_array_mut().unwrap();
        let input = accessors.len();
        accessors.push(json!({"bufferView":view,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]}));
        accessors.push(json!({"bufferView":view,"byteOffset":8,"componentType":5126,"count":2,"type":"VEC4"}));
        file["extensionsUsed"].as_array_mut().unwrap().push(json!("KHR_animation_pointer"));
        file["animations"] = json!([{"samplers":[{"input":input,"output":input+1}],"channels":[
            {"sampler":0,"target":{"path":"pointer","extensions":{"KHR_animation_pointer":{
                "pointer":"/materials/0/pbrMetallicRoughness/baseColorFactor"}}}}
        ]}]);
    });
    let disk = fs::read(temp.0.join(TARGET)).unwrap();
    drag_to_target(&mut app);
    let hit = hover_channel(&mut app, 1, TextureSlot::BaseColor);
    let before = app.world().resource::<AnimationEditorState>().current().unwrap().document.clone();
    release(&mut app, hit);
    let state = app.world().resource::<AnimationEditorState>();
    // 核对结构任务的完成回执，不能把松手未投递当作模型拒绝。
    assert!(state.transfer_work.is_none() && state.work.is_none());
    assert_eq!(state.structure_feedback.as_ref(), Some(&state.status));
    let english = feathrise_editor_ui::localization::EditorLocale::English.editor_notice(&state.status);
    assert_eq!(english, "Texture replacement canceled. Splitting materials[0] would disconnect its animation pointer.");
    assert!(Arc::ptr_eq(&state.current().unwrap().document, &before));
    assert_eq!(state.sessions.len(), 2);
    assert!(state.sessions.values().all(|s| s.cursor == 0 && s.saved_cursor == Some(0)
        && s.history.is_empty() && !s.dirty() && !s.transfer_dirty()));
    assert_eq!(fs::read(temp.0.join(TARGET)).unwrap(), disk);
}

#[test]
fn switching_channel_after_undoing_a_saved_drop_replaces_the_transfer_branch() {
    let (temp, mut app) = fixture();
    let source = fs::read(temp.0.join(SOURCE)).unwrap();
    for channel in [TextureSlot::BaseColor, TextureSlot::Normal] {
        drag_to_target(&mut app);
        let hit = hover_channel(&mut app, 1, channel);
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor, session.history.len()), (1, 1), "{}", state.status);
        assert!(session.transfer_dirty() && session.dirty());
        if channel == TextureSlot::Normal {
            assert_eq!(session.saved_cursor, None, "旧分支与新槽写入处于相同深度");
            assert!(!session.material_action(&PendingAction::Redo));
        }
        click(&mut app, Button::Save);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(&state.project_save_receipt, Some((_, Ok(())))), "{}", state.status);
        let session = state.current().unwrap();
        assert_eq!(session.saved_cursor, Some(1), "{}", state.status);
        assert!(!session.transfer_dirty() && !session.dirty());
        assert_eq!(session.projected_material_slot(1, ROOF.primitive), Some(ROOF));
        if channel == TextureSlot::BaseColor {
            click(&mut app, Button::Undo);
            let session = app.world().resource::<AnimationEditorState>().current().unwrap();
            assert_eq!((session.cursor, session.saved_cursor), (0, Some(1)));
            assert!(session.transfer_dirty());
            assert_eq!(session.projected_material_slot(0, ROOF.primitive), Some(ROOF));
        }
    }
    assert_eq!(fs::read(temp.0.join(SOURCE)).unwrap(), source);
    fs::rename(temp.0.join(SOURCE), temp.0.join("已移开的纹理库.glb")).unwrap();
    let saved = AnimationDocument::load(&temp.0.join(TARGET)).unwrap();
    let id = saved.slot_material(ROOF).unwrap().unwrap();
    let file = saved.source_structure().json();
    let material = &file["materials"][id];
    assert_eq!(material["normalTexture"]["index"], 2);
    assert_eq!(material["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
    let image = file["textures"][2]["source"].as_u64().unwrap() as usize;
    assert!(file["images"][image]["bufferView"].is_u64() && file["images"][image].get("uri").is_none());
}

#[test]
fn ime_escape_and_an_overlapping_source_tab_follow_the_common_drag_rules() {
    for source_tab in [false, true] {
        let (_temp, mut app) = fixture();
        drag_to_target(&mut app);
        let hit = hover_channel(&mut app, 1, TextureSlot::Normal);
        if source_tab {
            let id = app.world().resource::<AssetPreviewWorkspace>().tabs().find(|t| t.path == SOURCE).unwrap().id;
            point(&mut app, (GlbContentDropTarget(SOURCE.into(), id), EditorButtonClick::default()));
        }
        app.world_mut().insert_resource(feathrise_editor_core::EditorTextInputGuard { block_shortcuts: true });
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        let panel = app.world().resource::<State>();
        assert!(panel.drag.is_some());
        assert_eq!(panel.slot_hover.is_none(), source_tab);
        release(&mut app, hit);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!(session.cursor, usize::from(!source_tab));
        assert_eq!(session.transfer_dirty(), !source_tab);
    }
}

#[test]
fn texture_channels_and_whole_material_rows_reject_each_others_sources() {
    let material = ContentItem { kind: ContentKind::Material, id: 0 };
    for (source, wrong) in [(TEXTURE, Button::Slot(1)), (material, Button::Texture(1, TextureSlot::Normal))] {
        let (_temp, mut app) = slot_fixture(json!({"materials":[{"name":"青瓦"},{"name":"红瓦"}]}));
        drag_from_library(&mut app, source);
        let hit = point(&mut app, wrong);
        app.update();
        let panel = app.world().resource::<State>();
        assert!(panel.slots_open && panel.slot_hover.is_none());
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.status.contains(if source == TEXTURE { "纹理槽" } else { "材质槽" }));
        assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()));
    }
}

#[test]
fn texture_release_never_falls_back_to_a_tab_canvas_or_stale_selection() {
    for failure in ["tab", "canvas", "absent", "escape", "changed-node", "range-pending", "mixed-range", SOURCE, TARGET] {
        let (_temp, mut app) = fixture();
        drag_to_target(&mut app);
        let hit = if failure == "absent" {
            // 第二页没有第三个图元，即使残留按钮仍有坐标也不能落回当前选中行。
            point(&mut app, Button::Texture(2, TextureSlot::Normal))
        } else {
            hover_channel(&mut app, 1, TextureSlot::Normal)
        };
        match failure {
            "tab" | "canvas" => {
                let tab = app.world().resource::<AssetPreviewState>().selected_tab.unwrap();
                if failure == "tab" {
                    point(&mut app, (GlbContentDropTarget(TARGET.into(), tab), EditorButtonClick::default()));
                } else {
                    app.world_mut().resource_mut::<AnimationHost>().glb_drop_hover = Some(tab);
                }
                app.update();
                let panel = app.world().resource::<State>();
                assert!(panel.drop_hint.is_none() && panel.slot_hover.is_none());
            }
            "escape" => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            "changed-node" => {
                let path = app.world().resource::<State>().path.clone().unwrap();
                app.world_mut().resource_mut::<GlbTreeSelection>().select(
                    path, Some(ContentItem { kind: ContentKind::Node, id: 1 }), false, false, false,
                );
            }
            "range-pending" | "mixed-range" => {
                // 目录投影未完成，或范围中还含未表示的分组行。两者都不能以焦点冒充单选。
                let mut selection = app.world_mut().resource_mut::<GlbTreeSelection>();
                selection.begin_visible();
                if failure == "mixed-range" {
                    let node = ContentSpan { kind: ContentKind::Node, first: ROOF.node, last: ROOF.node };
                    selection.finish_visible(Arc::from([node]), 2, false);
                    app.update();
                }
            }
            SOURCE | TARGET => {
                let path = app.world().resource::<AnimationHost>().asset_root.join(failure);
                app.world_mut().resource_mut::<AnimationEditorState>().transfer_blocked.push(path);
            }
            "absent" => {}
            _ => unreachable!(),
        }
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()), "{failure}");
        if matches!(failure, "tab" | "canvas") {
            assert!(app.world().resource::<State>().show_feedback && state.status.contains("纹理槽"), "{failure}");
        }
    }
}

#[test]
fn texture_drop_on_canvas_explains_how_to_open_a_closed_slot_panel() {
    let (_temp, mut app) = fixture();
    drag_to_target(&mut app);
    let hit = hover_channel(&mut app, 1, TextureSlot::Normal);
    app.world_mut().resource_mut::<State>().slots_open = false;
    let tab = app.world().resource::<AssetPreviewState>().selected_tab;
    app.world_mut().resource_mut::<AnimationHost>().glb_drop_hover = tab;
    release(&mut app, hit);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.status.contains("替换材质槽") && app.world().resource::<State>().show_feedback);
    assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()));
}

#[test]
fn rig_preview_withdraws_a_hovered_texture_channel_before_release() {
    let (temp, mut app) = fixture();
    let motion = "拔剑.glb";
    fs::write(temp.0.join(motion), weapons()).unwrap();
    drag_to_target(&mut app);
    let hit = hover_channel(&mut app, 1, TextureSlot::Normal);
    request_rig_preview(&mut app, motion);
    run_until_idle(&mut app);
    app.update();
    let source = app.world().resource::<AnimationHost>().asset_root.join(motion);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.author_path(), Some(source.as_path()), "{}", state.status);
    let panel = app.world().resource::<State>();
    assert!(!panel.slots_open && panel.slot_hover.is_none());
    assert_eq!(app.world().get::<Node>(hit).unwrap().display, Display::None);
    release(&mut app, hit);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.author_path(), Some(source.as_path()));
    assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()));
}

#[test]
fn the_drop_row_overrides_the_remembered_selection_until_explicit_collapse() {
    let (_temp, mut app) = fixture();
    drag_to_target(&mut app);
    let hit = channel_control(&mut app, Button::Texture(0, TextureSlot::Occlusion));
    app.world_mut().get_mut::<RelativeCursorPosition>(hit).unwrap().cursor_over = false;
    let hovered = hover_channel(&mut app, 1, TextureSlot::Normal);
    assert_eq!(app.world().get::<Node>(hit).unwrap().display, Display::Flex);
    // 同一页从第二行的法线移到第一行的遮蔽，下一帧直接松手，不能复用上一帧的高亮。
    app.world_mut().get_mut::<RelativeCursorPosition>(hovered).unwrap().cursor_over = false;
    app.world_mut().get_mut::<RelativeCursorPosition>(hit).unwrap().cursor_over = true;
    release(&mut app, hit);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    let actual = MaterialSlot { primitive: ROOF.primitive - 1, ..ROOF };
    assert_eq!(app.world().resource::<State>().active_slot, Some(actual.primitive));
    assert_eq!(app.world().get::<Node>(hovered).unwrap().display, Display::None);
    let mat = session.document.slot_material(actual).unwrap().unwrap();
    assert_eq!(session.document.source_structure().json()["materials"][mat]["occlusionTexture"]["index"], 2);
    assert_eq!(session.document.slot_material(ROOF), Some(Some(0)));
    assert_eq!(session.projected_material_slot(1, actual.primitive), Some(actual));
    click(&mut app, Button::Slots);
    drag_from_library(&mut app, TEXTURE);
    assert!(!app.world().resource::<State>().slots_open);
    let stale = point(&mut app, Button::Texture(0, TextureSlot::Normal));
    release(&mut app, stale);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.cursor, session.history.len()), (1, 1));
    assert_eq!(session.document.content_count(ContentKind::Texture), 3);
}
