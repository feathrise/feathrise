//! 经过真实文档、混选任务和驱动回执，验证整批另存、取消、受检覆盖和写后冲突。

use super::*;
use crate::{
    composition::tests::{ACTION, MODEL},
    data::{ContentItem, GlbStructure, PrimitivePositionEdit, PrimitivePositionTransform, tests::TemporaryDirectory},
    editor_tests::{app_context, run_until_idle},
    resources::{Edit, Session},
};
use bevy::gltf::gltf::{Gltf, binary::Glb};
use feathrise_editor_animation_model::{host::AnimationHost, media::ExpandedAssetPreview};
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::{Value, json};
use std::fs;

fn changed(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let glb = Glb::from_slice(bytes).unwrap();
    let mut definition = serde_json::from_slice(&glb.json).unwrap();
    edit(&mut definition);
    Glb { json: serde_json::to_vec(&definition).unwrap().into(), ..glb }.to_vec().unwrap()
}

/// 只改访问器的实际数值，保留目录、缓冲长度和包围盒。
fn changed_view(view: usize, bytes: &[u8]) -> Vec<u8> {
    let mut glb = Glb::from_slice(MODEL).unwrap();
    let json: Value = serde_json::from_slice(&glb.json).unwrap();
    let offset = json["bufferViews"][view]["byteOffset"].as_u64().unwrap_or(0) as usize;
    glb.bin.as_mut().unwrap().to_mut()[offset..offset + bytes.len()].copy_from_slice(bytes);
    glb.to_vec().unwrap()
}

struct Fixture {
    _dir: TemporaryDirectory,
    app: App,
    panel: State,
}

impl Fixture {
    fn new(bytes: &[u8], draft: impl FnOnce(&mut AnimationDocument, &Path) -> Vec<Edit>) -> Self {
        let dir = TemporaryDirectory::new();
        let root = dir.0.canonicalize().unwrap();
        let path = root.join("source.glb");
        fs::write(&path, bytes).unwrap();
        let mut doc = AnimationDocument::load(&path).unwrap();
        let history = draft(&mut doc, &root);
        let mut session = Session::new(doc);
        session.cursor = history.len();
        session.history = history;
        let project = AnimationProjectIdentity { asset_root: root.clone(), context: Some(8) };
        let panel = State {
            path: Some(path.clone()), tab: Some(4), root: root.clone(), project: Some(project.clone()),
            shown: Some(session.document.clone()), version: Some(AnimationDocumentVersion::capture(&session)),
            model: (Some(Entity::PLACEHOLDER), None), ..default()
        };
        let (mut app, _, _) = app_context();
        app.init_resource::<GlbTreeSelection>().init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, crate::drive::drive);
        let world = app.world_mut();
        {
            let mut host = world.resource_mut::<AnimationHost>();
            host.project_identity = Some(project);
            host.asset_root = root;
            host.tab = PresetWorkspaceTab::AssetPreview;
            host.selected_asset = Some("source.glb".into());
            let mut media = world.resource_mut::<AssetPreviewWorkspace>();
            media.central_active = true;
            media.expanded = Some(ExpandedAssetPreview {
                id: 4, path: "source.glb".into(), return_tab: PresetWorkspaceTab::Scene,
                view: default(), image: default(), framed: false, target: default(), audio_position: 0.,
            });
            let mut preview = world.resource_mut::<AssetPreviewState>();
            preview.selected_path = Some("source.glb".into());
            preview.selected_tab = Some(4);
            let mut state = world.resource_mut::<AnimationEditorState>();
            state.active = Some(path.clone());
            state.sessions.insert(path, session);
        }
        Self { _dir: dir, app, panel }
    }

    fn select(&mut self, kind: ContentKind, id: usize) {
        let mut selection = self.app.world_mut().resource_mut::<GlbTreeSelection>();
        selection.select(self.panel.path.clone().unwrap(), Some(ContentItem { kind, id }), true, false, false);
        self.panel.selection_revision = Some(selection.revision);
    }

    fn start(&mut self, name: &str, overwrite: bool) -> Result<(), String> {
        let path = destination(&self.panel.root, name)?;
        self.app.world_mut().resource_scope(|world, mut state: Mut<AnimationEditorState>| {
            queue(&mut self.panel, &mut state, world.resource::<GlbTreeSelection>(), path, overwrite)
        })
    }

    fn finish(&mut self) -> &AnimationEditorState {
        run_until_idle(&mut self.app);
        self.app.world().resource::<AnimationEditorState>()
    }

    fn run(&mut self, name: &str, overwrite: bool) -> &AnimationEditorState {
        self.start(name, overwrite).unwrap();
        self.finish()
    }
}

#[test]
fn mixed_draft_exports_once_and_keeps_original_history_and_shared_dependencies() {
    let mut fixture = Fixture::new(MODEL, |doc, root| {
        let row = [ContentSpan { kind: ContentKind::Animation, first: 0, last: 0 }];
        ["a.glb", "b.glb"].into_iter().enumerate().map(|(i, name)| {
            let path = root.join(name);
            fs::write(&path, ACTION).unwrap();
            let mut source = AnimationDocument::load(&path).unwrap();
            source.clips[0].channels[2].keys[1].value[0] += i as f32;
            source.clips[0].events = [crate::data::AnimationEventMarker {
                name: format!("事件{i}"), start: 0.5, end: None, params: json!({"slot":i}),
            }].into();
            let edit = crate::composition::import(doc, &source, &row, false).unwrap();
            edit.apply(doc, true).unwrap();
            assert_eq!(fs::read(&path).unwrap(), ACTION);
            fs::rename(path, root.join(format!("{name}.moved"))).unwrap();
            edit
        }).collect()
    });
    let root = fixture.panel.root.clone();
    for (kind, id) in [(ContentKind::Node, 5), (ContentKind::Skin, 0), (ContentKind::Material, 0),
        (ContentKind::Animation, 1), (ContentKind::Animation, 0)]
    {
        fixture.select(kind, id);
    }
    fixture.start("out.glb", false).unwrap();
    assert!(fixture.start("busy.glb", false).is_err());
    let state = fixture.finish();
    assert!(state.selection_written, "{}", state.status);
    let receipt = state.selection_receipt.as_ref().unwrap();
    assert_eq!(receipt.path, root.join("out.glb"));
    assert_eq!(receipt.digest, files::destination_hash(&receipt.path).unwrap());
    assert!(receipt.readback_error.is_none() && receipt.clips == 2);
    let session = state.current().unwrap();
    assert!(session.dirty() && state.project_save_receipt.is_none());
    assert_eq!((session.cursor, session.saved_cursor, session.history.len()), (2, Some(0), 2));
    assert!(!root.join("busy.glb").exists());
    assert_eq!(fs::read(root.join("source.glb")).unwrap(), MODEL);
    fs::rename(root.join("source.glb"), root.join("source.moved")).unwrap();
    let disk = AnimationDocument::load(&receipt.path).unwrap();
    assert_eq!(disk.clips, session.document.clips);
    assert_ne!(disk.clips[0].name, disk.clips[1].name);
    assert_ne!(disk.clips[0].channels[2].keys[1].value, disk.clips[1].channels[2].keys[1].value);
    let model = Gltf::open(&receipt.path).unwrap();
    assert_eq!((model.meshes().count(), model.skins().count(), model.materials().count()), (1, 1, 1));
    assert_eq!(receipt.resources, disk.source_structure().resource_dependencies(&AtomicBool::new(false)).unwrap().resources.len());
}

#[test]
fn stable_animation_ids_survive_a_deleted_row_and_compact_only_in_the_copy() {
    let bytes = changed(ACTION, |json| {
        for name in ["移除", "保留"] {
            let mut clip = json["animations"][0].clone();
            clip["name"] = json!(name);
            json["animations"].as_array_mut().unwrap().push(clip);
        }
    });
    let mut fixture = Fixture::new(&bytes, |doc, _| {
        let edit = Edit::ClipSlot { position: 1, snapshot: doc.snapshot_clip(1).unwrap(), insert_forward: false };
        edit.apply(doc, true).unwrap();
        vec![edit]
    });
    fixture.select(ContentKind::Animation, 2);
    let state = fixture.run("out.glb", false);
    assert!(state.selection_written, "{}", state.status);
    assert_eq!(state.active_document().unwrap().clips[1].source_index, 2);
    let disk = AnimationDocument::load(&state.selection_receipt.as_ref().unwrap().path).unwrap();
    assert_eq!(disk.clips.len(), 1);
    assert_eq!((disk.clips[0].name.as_str(), disk.clips[0].source_index), ("保留", 0));
}

#[test]
fn a_shared_external_image_is_embedded_once_and_a_changed_source_blocks_the_next_write() {
    let bytes = changed(MODEL, |json| {
        json["images"] = json!([{"uri":"test.png"}]);
        json["textures"] = json!([{"source":0}, {"source":0}]);
    });
    let mut fixture = Fixture::new(&bytes, |doc, root| {
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255])).save(root.join("test.png")).unwrap();
        *doc = AnimationDocument::load(&root.join("source.glb")).unwrap();
        vec![]
    });
    let root = fixture.panel.root.clone();
    fixture.select(ContentKind::Texture, 0);
    fixture.select(ContentKind::Texture, 1);
    fixture.select(ContentKind::Image, 0);
    let state = fixture.run("out.glb", false);
    assert!(state.selection_written, "{}", state.status);
    fs::write(root.join("test.png"), b"changed").unwrap();
    let state = fixture.run("stale.glb", false);
    assert!(state.selection_receipt.is_none() && !root.join("stale.glb").exists());
    for name in ["test.png", "source.glb"] {
        fs::rename(root.join(name), root.join(format!("{name}.moved"))).unwrap();
    }
    let copy = Gltf::open(root.join("out.glb")).unwrap();
    assert_eq!((copy.textures().count(), copy.images().count()), (2, 1));
    let bevy::gltf::gltf::image::Source::View { view, .. } = copy.images().next().unwrap().source()
        else { panic!("副本仍然依赖外部图像"); };
    let data = &copy.blob.as_deref().unwrap()[view.offset()..view.offset() + view.length()];
    assert_eq!(image::load_from_memory(data).unwrap().to_rgba8().into_raw(), [10, 20, 30, 255]);
}

#[test]
fn a_linked_image_named_glb_cannot_be_offered_for_overwrite() {
    let bytes = changed(MODEL, |json| json["images"] = json!([{"uri":"shared.glb"}]));
    let mut fixture = Fixture::new(&bytes, |doc, root| {
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .save_with_format(root.join("shared.glb"), image::ImageFormat::Png).unwrap();
        *doc = AnimationDocument::load(&root.join("source.glb")).unwrap();
        vec![]
    });
    let root = fixture.panel.root.clone();
    let linked = root.join("shared.glb");
    let image = fs::read(&linked).unwrap();
    fixture.select(ContentKind::Image, 0);
    let state = fixture.run("shared.glb", false);
    assert!(state.status.contains("外部资源"), "{}", state.status);
    assert!(state.export_overwrite.is_none() && state.export_guard.is_none());
    assert!(state.selection_receipt.is_none() && !state.selection_written);
    // 只保护实际依赖的路径，另一目录里的同名普通 GLB 仍可经确认覆盖。
    fs::create_dir(root.join("copies")).unwrap();
    fs::write(root.join("copies/shared.glb"), MODEL).unwrap();
    assert!(fixture.run("copies/shared.glb", false).export_overwrite.is_some());
    assert!(fixture.run("copies/shared.glb", true).selection_written);
    assert_eq!(fs::read(linked).unwrap(), image);
    assert_eq!(fs::read(root.join("source.glb")).unwrap(), bytes);
}

#[test]
fn a_new_path_waits_for_host_reservations_and_rejects_late_changes_before_work() {
    for change in ["reserve", "scene", "selection", "tab", "session", "escape"] {
        let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
        let path = fixture.panel.root.join("out.glb");
        fixture.select(ContentKind::Animation, 0);
        fixture.start("out.glb", false).unwrap();
        let world = fixture.app.world_mut();
        let state = world.resource::<AnimationEditorState>();
        assert!(state.busy() && state.export_pending.is_some() && state.work.is_none());
        assert_eq!(state.status, "正在导出…");
        assert_eq!(state.composition_output.as_ref(), Some(&path));
        match change {
            "reserve" => world.resource_mut::<AnimationHost>().file_reserved_sources.push(path.clone()),
            "scene" => world.resource_mut::<AnimationEditorState>().transfer_blocked.push(path.clone()),
            "selection" => fixture.select(ContentKind::Animation, 0),
            "tab" => {
                world.resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id += 1;
                world.resource_mut::<AssetPreviewState>().selected_tab = Some(5);
                world.resource_mut::<AnimationEditorState>().status = "新标签".into();
            }
            "session" => {
                // 原路径、文件内容及标签均不变，只换会话身份。
                let source = fixture.panel.path.clone().unwrap();
                let session = Session::new(AnimationDocument::load(&source).unwrap());
                let mut state = world.resource_mut::<AnimationEditorState>();
                state.sessions.insert(source, session);
                state.status = "新标签".into();
            }
            _ => { world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape); }
        }
        let state = fixture.finish();
        assert!(!path.exists() && state.selection_receipt.is_none(), "{change} {}", state.status);
        assert!(state.composition_ticket.is_none() && state.composition_output.is_none());
        assert!(state.transfer_work.is_none() && state.export_pending.is_none() && !state.busy());
        match change {
            "tab" | "session" => assert_eq!(state.status, "新标签"),
            "scene" => assert!(state.status.contains("场景"), "{}", state.status),
            _ => assert!(state.status.contains("已取消"), "{change} {}", state.status),
        }
    }
}

#[test]
fn overwrite_cannot_replace_another_draft_that_became_dirty_while_waiting() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    let target = fixture.panel.root.join("out.glb");
    fs::write(&target, MODEL).unwrap();
    fixture.select(ContentKind::Animation, 0);
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    fixture.start("out.glb", true).unwrap();
    let mut other = Session::new(AnimationDocument::load(&target).unwrap());
    other.saved_cursor = None;
    fixture.app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(target.clone(), other);
    let state = fixture.finish();
    assert!(state.selection_receipt.is_none() && !state.busy());
    assert!(state.sessions.get(&target).unwrap().dirty());
    assert_eq!(fs::read(target).unwrap(), MODEL);
    assert!(fixture.start("out.glb", false).is_err());
}

#[test]
fn cancellation_holds_the_slot_and_rejects_late_confirmation_but_ime_escape_does_not() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    let target = fixture.panel.root.join("out.glb");
    fs::write(&target, MODEL).unwrap();
    fixture.select(ContentKind::Animation, 0);
    fixture.panel.export = true;
    fixture.start("out.glb", false).unwrap();
    let original = fixture.panel.output_request.clone();
    {
        let mut state = fixture.app.world_mut().resource_mut::<AnimationEditorState>();
        // 单独启动真实 IO，暂不轮询结果。即使确认已经产生，取消后也不再授予覆盖资格。
        start_export(&mut state, true);
        assert!(super::super::cancel_output(&mut fixture.panel, &mut state));
        assert!(state.busy() && state.work.is_some() && state.composition_ticket.is_none());
        assert!(state.transfer_work.as_ref().unwrap().cancel.load(Ordering::Acquire));
        assert_eq!(state.composition_output.as_ref(), Some(&target));
    }
    assert!(fixture.start("busy.glb", false).is_err());
    let state = fixture.finish();
    assert!(!state.busy() && state.export_overwrite.is_none() && state.export_guard.is_none());
    assert!(state.composition_output.is_none() && state.transfer_work.is_none());
    assert_eq!(fs::read(&target).unwrap(), MODEL);

    // 同一路径的旧取消事件也不能撤销新请求，输入法处理 Esc 后本帧仍保留有效确认。
    fixture.panel.export = true;
    fixture.start("out.glb", false).unwrap();
    let world = fixture.app.world_mut();
    let mut stale = State { output_request: original, export: true, exporting: true, ..default() };
    assert!(!super::super::cancel_output(&mut stale, &mut world.resource_mut::<AnimationEditorState>()));
    world.insert_resource(feathrise_editor_core::EditorTextInputGuard { block_shortcuts: true });
    world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    assert!(fixture.finish().export_overwrite.is_some());
    assert!(fixture.run("out.glb", true).selection_written);
    assert_eq!(AnimationDocument::load(&target).unwrap().clips.len(), 1);
}

#[test]
fn one_unsupported_item_rejects_new_and_existing_outputs_without_polluting_valid_retry() {
    let bytes = changed(MODEL, |json| {
        json["extensionsUsed"] = json!(["VENDOR_p3_probe"]);
        json["materials"].as_array_mut().unwrap().push(json!({
            "name":"BadProbe","extensions":{"VENDOR_p3_probe":{"texture":0}}
        }));
    });
    let mut fixture = Fixture::new(&bytes, |_, _| vec![]);
    let root = fixture.panel.root.clone();
    fixture.select(ContentKind::Node, 5);
    fixture.select(ContentKind::Material, 1);
    let state = fixture.run("out.glb", false);
    assert!(state.status.contains("VENDOR_p3_probe"), "{}", state.status);
    assert!(!state.selection_written && state.selection_receipt.is_none());
    assert!(!root.join("out.glb").exists());
    fs::write(root.join("out.glb"), b"old").unwrap();
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    let state = fixture.run("out.glb", true);
    assert!(state.status.contains("VENDOR_p3_probe") && state.selection_receipt.is_none());
    assert_eq!(fs::read(root.join("out.glb")).unwrap(), b"old");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    fixture.select(ContentKind::Material, 1); // Ctrl 只撤销坏材质的选中态。
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    assert!(fixture.run("out.glb", true).selection_written);
}

#[test]
fn invalid_joint_weights_or_inverse_bind_reject_the_entire_selection() {
    // 只改合法访问器内部的实际数值。引用表和每个缓冲长度保持正确。
    for (view, bad, reason) in [
        (2_usize, 5_u32.to_le_bytes(), "关节槽"),
        (3, f32::NAN.to_le_bytes(), "权重"),
        (3, 0.0_f32.to_le_bytes(), "权重总和"),
        (3, 0.5_f32.to_le_bytes(), "权重总和"),
        (5, 0.0_f32.to_le_bytes(), "逆绑定"),
        (5, f32::INFINITY.to_le_bytes(), "逆绑定"),
    ] {
        let mut fixture = Fixture::new(&changed_view(view, &bad), |_, _| vec![]);
        fixture.select(ContentKind::Node, 5);
        fixture.select(ContentKind::Material, 0);
        let state = fixture.run("out.glb", false);
        assert!(state.status.contains(reason), "{}", state.status);
        assert!(state.selection_receipt.is_none() && !state.selection_written);
        assert_eq!(fs::read_dir(&fixture.panel.root).unwrap().count(), 1);
    }
}

#[test]
fn invalid_positions_indices_or_attribute_counts_never_create_or_replace_a_batch() {
    for (bytes, reason) in [
        (changed_view(0, &f32::NAN.to_le_bytes()), "位置"),
        (changed(MODEL, |json| json["accessors"][0]["componentType"] = json!(5125)), "位置"),
        (changed_view(4, &4_u16.to_le_bytes()), "索引"),
        (changed(MODEL, |json| json["accessors"][1]["count"] = json!(3)), "顶点属性数量"),
        (changed(MODEL, |json| {
            json["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":6}]);
            let mut target = json["accessors"][0].clone();
            target["count"] = json!(3);
            json["accessors"].as_array_mut().unwrap().push(target);
        }), "形态目标"),
    ] {
        let mut fixture = Fixture::new(&bytes, |_, _| vec![]);
        let root = fixture.panel.root.clone();
        fixture.select(ContentKind::Node, 5);
        fixture.select(ContentKind::Material, 0);
        let state = fixture.run("out.glb", false);
        assert!(state.status.contains(reason) && state.selection_receipt.is_none(), "{}", state.status);
        assert!(!root.join("out.glb").exists());
        fs::write(root.join("out.glb"), b"old").unwrap();
        assert!(fixture.run("out.glb", false).export_overwrite.is_some());
        let state = fixture.run("out.glb", true);
        assert!(state.status.contains(reason) && state.selection_receipt.is_none(), "{}", state.status);
        assert_eq!(state.active_document().unwrap().disk_bytes().as_ref(), bytes);
        assert_eq!(fs::read(root.join("source.glb")).unwrap(), bytes);
        assert_eq!(fs::read(root.join("out.glb")).unwrap(), b"old");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    }
}

#[test]
fn selected_accessors_project_only_their_sparse_views_and_deferred_position_blocks() {
    let cancel = AtomicBool::new(false);
    let mut draft = GlbStructure::from_bytes(MODEL).unwrap();
    let (positions, indices) = draft.primitive_geometry(5, 0).unwrap();
    let moved: Vec<_> = positions.iter().map(|p| *p + Vec3::X).collect();
    let edit = PrimitivePositionEdit {
        primitive: 0, expected_positions: &positions, expected_indices: &indices, positions: &moved,
    };
    // 夹具带法线。明确记录四个顶点的纯平移，方向无需旋转。
    let translate = PrimitivePositionTransform {
        primitive: 0, local_linear: Mat3::IDENTITY, affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[],
    };
    assert!(draft.replace_mesh_positions_transformed(5, 0, &[edit], &[translate]).unwrap());
    draft.validate_export_geometry(&cancel).unwrap();
    assert_eq!(draft.primitive_geometry(5, 0).unwrap().0, moved);
    assert!(draft.validate_export_geometry(&AtomicBool::new(true)).is_err());

    // 无基础视图时 4 号视图给出稀疏索引 0，0 号视图提供值。其余位置按零读取。
    for invalid in [false, true] {
        let bytes = if invalid { changed_view(0, &f32::NAN.to_le_bytes()) } else { MODEL.to_vec() };
        let bytes = changed(&bytes, |json| {
            let position = &mut json["accessors"][0];
            position.as_object_mut().unwrap().remove("bufferView");
            position["sparse"] = json!({"count":1, "indices":{"bufferView":4,"componentType":5123},
                "values":{"bufferView":0}});
            json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":99}));
        });
        let result = GlbStructure::from_bytes(&bytes).unwrap().validate_export_geometry(&cancel);
        if invalid { assert!(result.unwrap_err().contains("位置")); } else { result.unwrap(); }
    }
}

#[test]
fn static_lines_use_the_same_index_check_without_requiring_triangles_or_skin() {
    let bytes = changed(MODEL, |json| {
        json["nodes"][5].as_object_mut().unwrap().remove("skin");
        let part = &mut json["meshes"][0]["primitives"][0];
        part["mode"] = json!(1);
        for key in ["JOINTS_0", "WEIGHTS_0"] { part["attributes"].as_object_mut().unwrap().remove(key); }
    });
    let mut fixture = Fixture::new(&bytes, |_, _| vec![]);
    fixture.select(ContentKind::Node, 5);
    let state = fixture.run("out.glb", false);
    assert!(state.selection_written, "{}", state.status);
    let model = Gltf::open(&state.selection_receipt.as_ref().unwrap().path).unwrap();
    assert_eq!(model.skins().count(), 0);
    assert_eq!(model.meshes().next().unwrap().primitives().next().unwrap().mode(), bevy::gltf::gltf::mesh::Mode::Lines);
}

#[test]
fn skeleton_root_must_contain_every_joint() {
    let bytes = changed(MODEL, |json| json["skins"][0]["skeleton"] = json!(1));
    let mut fixture = Fixture::new(&bytes, |_, _| vec![]);
    fixture.select(ContentKind::Node, 5);
    let state = fixture.run("out.glb", false);
    assert!(state.status.contains("骨架根") && state.selection_receipt.is_none(), "{}", state.status);
    assert!(!fixture.panel.root.join("out.glb").exists());
}

#[test]
fn weights_are_summed_across_all_sets_and_inverse_bind_matrices_can_be_implicit() {
    let mut glb = Glb::from_slice(MODEL).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    json["skins"][0].as_object_mut().unwrap().remove("inverseBindMatrices");
    let bin = glb.bin.as_mut().unwrap().to_mut();
    let start = json["bufferViews"][3]["byteOffset"].as_u64().unwrap() as usize;
    for vertex in bin[start..start + 64].chunks_exact_mut(16) {
        vertex[..4].copy_from_slice(&0.5_f32.to_le_bytes());
    }
    // 第一组槽 2 和新增槽 0 各占一半。两组共享同一个权重访问器。
    let next = bin.len();
    bin.extend([0; 32]);
    json["buffers"][0]["byteLength"] = json!(bin.len());
    json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0, "byteOffset":next, "byteLength":32}));
    json["accessors"].as_array_mut().unwrap().push(json!({"bufferView":6, "componentType":5123, "count":4, "type":"VEC4"}));
    let attributes = &mut json["meshes"][0]["primitives"][0]["attributes"];
    attributes["JOINTS_1"] = json!(6);
    attributes["WEIGHTS_1"] = json!(3);
    glb.json = serde_json::to_vec(&json).unwrap().into();
    let mut fixture = Fixture::new(&glb.to_vec().unwrap(), |_, _| vec![]);
    fixture.select(ContentKind::Node, 5);
    let state = fixture.run("out.glb", false);
    assert!(state.selection_written, "{}", state.status);
    let model = Gltf::open(&state.selection_receipt.as_ref().unwrap().path).unwrap();
    let part = model.meshes().next().unwrap().primitives().next().unwrap();
    let weights = |set| part.get(&bevy::gltf::gltf::Semantic::Weights(set)).unwrap().index();
    assert_eq!(weights(0), weights(1));
    assert!(model.skins().next().unwrap().inverse_bind_matrices().is_none());
}

#[test]
fn a_broken_clip_never_publishes_a_partial_batch() {
    for malformed in ["channel", "empty", "duplicate", "matrix"] {
        let bytes = changed(ACTION, |json| {
            let mut other = json["animations"][0].clone();
            match malformed {
                "empty" => other["channels"] = json!([]),
                "duplicate" => other["channels"][2]["target"]["node"] = json!(1),
                "matrix" => {
                    json["nodes"][2].as_object_mut().unwrap().remove("translation");
                    json["nodes"][2]["matrix"] = json!(Mat4::IDENTITY.to_cols_array());
                }
                _ => other["channels"][2]["target"]["path"] = json!("unknown"),
            }
            json["animations"].as_array_mut().unwrap().push(other);
        });
        let mut fixture = Fixture::new(&bytes, |_, _| vec![]);
        fixture.select(ContentKind::Animation, 0);
        fixture.select(ContentKind::Animation, 1);
        let state = fixture.run("out.glb", false);
        assert!(state.selection_receipt.is_none() && !state.selection_written, "{malformed}");
        assert!(["动画", "通道", "矩阵", "轨道"].iter().any(|reason| state.status.contains(*reason)), "{}", state.status);
        assert!(!fixture.panel.root.join("out.glb").exists());
    }
}

#[test]
fn overwrite_uses_confirmed_disk_version_and_never_replaces_source() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    fixture.select(ContentKind::Animation, 0);
    let root = fixture.panel.root.clone();
    let path = root.join("out.glb");
    assert!(destination(&root, "../bad.glb").is_err());
    assert!(destination(&root, "bad.gltf").is_err());
    assert!(fixture.start("source.glb", false).is_err());
    #[cfg(windows)]
    assert!(fixture.start("SOURCE.glb", false).is_err());
    assert!(fixture.run("out.glb", false).selection_written);
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    fs::write(&path, b"another writer").unwrap();
    assert!(fixture.run("out.glb", true).selection_receipt.is_none());
    assert_eq!(fs::read(&path).unwrap(), b"another writer");
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    assert!(fixture.run("other.glb", true).selection_receipt.is_none());
    assert!(!root.join("other.glb").exists());
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    fixture.select(ContentKind::Animation, 0);
    fixture.select(ContentKind::Animation, 0);
    assert!(fixture.start("out.glb", true).is_err(), "同一文档的旧选区确认不能重用");
    assert!(fixture.run("out.glb", false).export_overwrite.is_some());
    assert!(fixture.run("out.glb", true).selection_written);
    assert_eq!(AnimationDocument::load(&path).unwrap().clips.len(), 1);
    assert_eq!(fs::read(root.join("source.glb")).unwrap(), ACTION);
}

#[test]
fn main_scene_is_protected_before_confirmation_and_at_the_last_replace_attempt() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    fixture.select(ContentKind::Animation, 0);
    let root = fixture.panel.root.clone();
    let directory = root.join("level");
    fs::create_dir(&directory).unwrap();
    let scene = directory.join("scene.glb");
    let manifest = directory.join("scene.scene_manifest.json");
    fs::write(&manifest, b"{}").unwrap();
    let state = fixture.run("level/SCENE.glb", false);
    assert!(state.status.contains("主场景") && state.selection_receipt.is_none(), "{}", state.status);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    fs::write(&scene, MODEL).unwrap();
    let state = fixture.run("level/scene.glb", false);
    assert!(state.status.contains("主场景") && state.export_overwrite.is_none());
    assert!(fixture.run("level/other.glb", false).selection_written);
    assert!(fixture.run("scene.glb", false).selection_written);
    assert!(fixture.run("scene.glb", false).export_overwrite.is_some());
    assert!(fixture.run("scene.glb", true).selection_written);

    // 获得普通同名文件的覆盖确认后出现清单，旧授权不能写入场景。
    fs::remove_file(&manifest).unwrap();
    assert!(fixture.run("level/scene.glb", false).export_overwrite.is_some());
    fs::write(&manifest, b"{}").unwrap();
    let state = fixture.run("level/scene.glb", true);
    assert!(state.status.contains("主场景") && state.selection_receipt.is_none());
    assert_eq!(fs::read(&scene).unwrap(), MODEL);

    // 同一事务在暂存完成、校验原件时发现新清单，最终替换回调也必须拦截。
    fs::remove_file(&manifest).unwrap();
    let baseline = files::destination_hash(&scene).unwrap();
    let result = files::replace_confirmed_with_source(&scene, ACTION, &baseline, || {
        fs::write(&manifest, b"{}").unwrap();
        Ok(())
    }, || output_path(&root, &scene, fixture.panel.shown.as_deref().unwrap()).map(drop));
    assert!(result.unwrap_err().contains("主场景"));
    assert_eq!(fs::read(scene).unwrap(), MODEL);
    assert_eq!(fs::read_dir(directory).unwrap().count(), 3);
}

#[test]
fn overwrite_rechecks_the_target_after_verifying_the_source() {
    let dir = TemporaryDirectory::new();
    let target = dir.0.join("other.glb");
    fs::write(&target, MODEL).unwrap();
    let baseline = files::destination_hash(&target).unwrap();
    let result = files::replace_confirmed_with_source(&target, ACTION, &baseline, || {
        fs::write(&target, b"external edit").unwrap();
        Ok(())
    }, || Ok(()));
    assert!(result.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"external edit");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn overwrite_rejects_a_new_file_at_the_same_path_during_the_final_permit() {
    let fixture = Fixture::new(ACTION, |_, _| vec![]);
    let root = &fixture.panel.root;
    let source = fixture.panel.shown.as_deref().unwrap();
    let target = root.join("out.glb");
    fs::write(&target, MODEL).unwrap();
    let baseline = files::destination_hash(&target).unwrap();
    let other = changed(MODEL, |json| json["asset"]["generator"] = json!("external editor"));
    let result = files::replace_confirmed_with_source(&target, ACTION, &baseline, || {
        assert!(source.disk_unchanged(&root.join("source.glb")).unwrap());
        Ok(())
    }, || {
        // 在最终路径校验开始时，让另一写入者原子换入同名版本。无需依赖耗时或线程抢占。
        std::thread::scope(|s| s.spawn(|| files::atomic_write(&target, &other)).join().unwrap().unwrap());
        assert_eq!(output_path(root, &target, source)?.1, target);
        Ok(())
    });
    assert!(fs::read(&target).unwrap() == other, "不得覆盖确认后换入的其他版本");
    assert!(result.is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn source_changed_before_commit_keeps_the_draft_and_removes_the_stage() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    let root = fixture.panel.root.clone();
    fixture.select(ContentKind::Animation, 0);
    fs::write(root.join("source.glb"), b"external edit").unwrap();
    let state = fixture.run("out.glb", false);
    assert!(state.selection_receipt.is_none() && !state.selection_written);
    assert!(state.status.contains("外部修改"), "{}", state.status);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert_eq!(fs::read(root.join("source.glb")).unwrap(), b"external edit");
    assert_eq!(state.active_document().unwrap().disk_bytes().as_ref(), ACTION);
}

#[test]
fn cancellation_prevents_creation_and_overwrite_but_does_not_erase_an_actual_write() {
    let mut fixture = Fixture::new(ACTION, |_, _| vec![]);
    fixture.select(ContentKind::Animation, 0);
    let root = fixture.panel.root.clone();
    let path = root.join("out.glb");
    let source = root.join("source.glb");
    let state = fixture.run("out.glb", false);
    let session = state.current().unwrap();
    let request = Arc::new(TransferWork {
        project: AnimationProjectIdentity { asset_root: root.clone(), context: Some(8) },
        target: TransferFile::capture(4, &source, session), model: (Some(Entity::PLACEHOLDER), None),
        live_source: None, cancel: Arc::new(AtomicBool::new(false)),
    });
    let invoke = |target, overwrite, ticket| bevy::tasks::block_on(export(
        request.clone(), ticket, session.document.clone(),
        Arc::from([ContentSpan { kind: ContentKind::Animation, first: 0, last: 0 }]), target, overwrite,
    ));
    assert!(invoke(root.join("cancelled.glb"), None, Weak::new()).is_err());
    assert!(!root.join("cancelled.glb").exists());
    let permit = Arc::new(());
    request.cancel.store(true, Ordering::Release);
    fs::write(&path, b"another writer").unwrap();
    let baseline = files::destination_hash(&path).unwrap();
    assert!(invoke(path.clone(), Some((path.clone(), baseline)), Arc::downgrade(&permit)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"another writer");

    // 回读期间另一写入者抢先更改产物。旧标签的真实发布记录仍保留，不能转成新标签的成功提示。
    let mut state = fixture.app.world_mut().resource_mut::<AnimationEditorState>();
    let receipt = state.selection_receipt.take().unwrap();
    finish_export(&mut state, &source, true, Ok(readback(receipt)));
    assert!(!state.selection_written && state.status.contains("已写入，重开验证失败"));
    let receipt = state.selection_receipt.take().unwrap();
    assert!(receipt.readback_error.is_some());
    state.status = "新会话".into();
    finish_export(&mut state, &source, false, Ok(SelectionOutput::Written(receipt)));
    assert_eq!(state.status, "新会话");
    assert_eq!(state.selection_receipt.as_ref().unwrap().path, path);
}
