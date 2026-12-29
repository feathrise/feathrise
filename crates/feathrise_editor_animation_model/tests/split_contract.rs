//! 从动画会话的旧入口调用拆分后的曲线、GLB 编辑和受检保存，验证同一份草稿能跨库往返。

use feathrise_editor_animation_data::data::{Channel, Clip, Keyframe, Node, material_animation::ROUGHNESS};
use feathrise_editor_animation_model::{
    data::{
        self, ContentItem,
        tests::{TemporaryDirectory, copied_objects::weapons, fixture_parts, glb, test_document},
    },
    request::GlbTreeSelection,
    resources::{Edit, Session, StructureOrigin},
};
use feathrise_editor_glb_edit::data::{AnimationDocument, ContentKind, GlbParent, GlbStructure};
use std::{
    env, fs,
    path::Path,
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};

fn delete_clip(doc: &mut data::AnimationDocument, position: usize) {
    let snapshot = doc.snapshot_clip(position).unwrap();
    Edit::ClipSlot { position, snapshot, insert_forward: false }.apply(doc, true).unwrap();
}

#[test]
fn large_selection_uses_live_clip_ids_and_rejects_another_draft() {
    // 通过正式命令分配编号，删除中间和末尾片段，保留不能靠当前行数推算的编号空洞。
    let mut doc: AnimationDocument = test_document();
    for index in 2..1024 {
        let mut clip = doc.new_imported_clip(&format!("招式 {index}"));
        clip.push_existing_channel(doc.clips[1].channels[0].clone()).unwrap();
        Edit::AppendClip(Arc::new(clip)).apply(&mut doc, true).unwrap();
    }
    delete_clip(&mut doc, 1023);
    delete_clip(&mut doc, 512);
    let doc = Arc::new(doc);
    let path = doc.source_path();
    let item = |id| Some(ContentItem { kind: ContentKind::Animation, id });
    let mut selection = GlbTreeSelection::default();
    selection.select(path.into(), item(0), false, false, false);
    selection.all_in_document(&doc, ContentKind::Animation);
    // 两次 Ctrl 减选跨过空洞。第二次由原选区任务处理，完成前不允许冻结半份选区。
    for id in [511, 513] {
        selection.select(path.into(), item(id), true, false, false);
    }
    assert!(selection.frozen_spans_in(path, &doc).is_empty());
    let (spans, count, valid) = selection.file_edit().unwrap()();
    selection.finish_visible(spans, count, valid);
    assert!(selection.only_animations());
    assert_eq!(selection.visible_count(), Some(1020));
    let frozen = selection.frozen_spans_in(path, &doc);
    let rows = doc.tree_rows_checked(&frozen, || false).unwrap();
    let ids = doc.resolve_content(&rows).unwrap();
    assert!(ids.iter().map(|item| item.id).eq((0..511).chain(514..1023)));

    let copy = |cancel| doc.duplicate_selected_clips(&frozen, Some(count), &AtomicBool::new(cancel));
    assert!(copy(true).unwrap_err().contains("取消"));
    let copied = copy(false).unwrap();
    assert_eq!(doc.clips.len(), 1022);
    assert_eq!(copied.clips.len(), doc.clips.len() + count);
    assert_eq!(copied.clips[doc.clips.len()].source_index, 1024);
    assert_eq!(copied.clips[doc.clips.len() + 511].name, "招式 514 副本");
    assert!(Arc::ptr_eq(&doc.source_identity, &copied.source_identity));
    assert!(selection.frozen_spans_in(path, &copied).is_empty());
}

const REOPEN_ROOT: &str = "FEATHRISE_ANIMATION_SPLIT_REOPEN_ROOT";
const REOPENED: &str = "FEATHRISE_ANIMATION_SPLIT_REOPENED";

fn verify_reopened(root: &Path) {
    assert!(!root.join("武器.glb").try_exists().unwrap());
    assert!(root.join("武器.移开").is_file());
    let session = Session::new(AnimationDocument::load(&root.join("侠客.glb")).unwrap());
    let doc: &data::AnimationDocument = &session.document;
    assert!(!doc.has_external_files());
    assert!(!doc.read_only && doc.warnings.is_empty(), "{:?}", doc.warnings);
    assert_eq!(doc.clips.len(), 2);
    let visible = doc.scene_node_indices();
    let guard = doc.selected_clip(0).unwrap();
    assert_eq!(guard.name, "守势");
    assert_eq!(guard.channels[0].node, 0);
    assert!(visible.contains(&0));
    assert_eq!(doc.nodes[0].name, "骨架");
    assert_eq!(doc.nodes[0].parent, None, "导入不得将原场景根挂到新节点下");
    assert_eq!(guard.channels[0].sample(1.), [1., 2., 3.]);
    let clip: &Clip = doc.selected_clip(1).unwrap();
    assert_eq!(clip.name, "拔剑");
    assert_eq!(clip.events[0].name, "出鞘");
    // 未选入剑组父节点。长剑独有的草稿新键需要补偿父平移，剑鞘仍沿用原共享采样器的值。
    let sword: &Channel = &clip.channels[0];
    let key: &Keyframe = &sword.keys[1];
    let node: &Node = &doc.nodes[sword.node];
    assert_eq!(node.name, "长剑");
    assert_eq!(node.parent, None);
    assert_eq!(key.time, 1.0);
    assert_eq!(key.value, [8.0, 10.0, 9.0]);
    let sheath = &clip.channels[1];
    assert_eq!(doc.nodes[sheath.node].name, "剑鞘");
    assert_eq!(doc.nodes[sheath.node].parent, None);
    assert!(visible.contains(&sword.node) && visible.contains(&sheath.node));
    assert_eq!(sheath.sample(1.0), [1.0, 2.0, 3.0]);
    assert_eq!([sword.source_index(), sheath.source_index()], [0, 1]);
    // 不能只比较两个可空的索引。沿引用走到实际图元、材质和重映射后的粗糙度轨。
    let scene = doc.source_structure().json();
    let mesh = scene["nodes"][sword.node]["mesh"].as_u64().unwrap() as usize;
    assert_eq!(scene["nodes"][sheath.node]["mesh"], mesh);
    let material = scene["meshes"][mesh]["primitives"][0]["material"].as_u64().unwrap() as usize;
    assert_eq!(scene["materials"][material]["name"], "青钢");
    let roughness = clip.channels.iter().find(|c| c.node == sword.node && c.path == ROUGHNESS).unwrap();
    assert_eq!(roughness.sample(0.), [0.3]);
}

#[test]
fn copied_animation_reopens_without_source() {
    if let Some(root) = env::var_os(REOPEN_ROOT) {
        verify_reopened(Path::new(&root));
        println!("{REOPENED}");
        return;
    }
    let dir = TemporaryDirectory::new();
    let source = dir.0.join("武器.glb");
    let target = dir.0.join("侠客.glb");
    let original = weapons();
    fs::write(&source, &original).unwrap();
    // 目标本来已有可见模型。导入后既要保留其场景根，也要挂上新根。
    let (mut scene, binary) = fixture_parts();
    scene["scenes"] = serde_json::json!([{"nodes": [0]}]);
    scene["animations"][1]["name"] = "守势".into();
    fs::write(&target, glb(&scene, &binary)).unwrap();
    let mut weapon = data::AnimationDocument::load(&source).unwrap();
    weapon.clips[0].channels[0].insert_key(1.0, vec![7.0, 8.0, 9.0]).unwrap();
    let frozen: Arc<GlbStructure> = weapon.structure_snapshot().unwrap();
    let mut before = AnimationDocument::load(&target).unwrap();
    let initial_bytes = before.disk_bytes().clone();
    let initial_nodes = before.nodes.len();
    delete_clip(&mut before, 0);
    let after = Arc::new(
        before
            .edit_structure(|draft: &mut data::GlbStructure| {
                draft.copy_subtrees_from(&frozen, &[1, 2], GlbParent::Scene(0), &dir.0, &AtomicBool::new(false))?;
                Ok(())
            })
            .unwrap(),
    );
    let history =
        Edit::Structure { before: Arc::new(before), after: after.clone(), origin: StructureOrigin::ObjectImport };

    // 此隔离目录最初只有来源和目标。等 SDK 实际创建暂存文件才撤回许可，避免依赖回调次数。
    let file_count = || fs::read_dir(&dir.0).unwrap().count();
    let (rejected, published) = after
        .save_rebased_checked(&target, || if file_count() > 2 { Err("撤回组合发布许可".into()) } else { Ok(()) });
    assert!(rejected.unwrap_err().contains("撤回组合发布许可"));
    assert!(!published);
    assert_eq!(file_count(), 2);
    assert_eq!(fs::read(&target).unwrap(), initial_bytes.as_ref());

    // 撤销和重做之间再保存一次。每次历史恢复都要跟随最新磁盘基线，不能复用初次打开的字节。
    let mut saved = after.save_rebased(&target).unwrap();
    assert_eq!(saved.clip_id_from_disk_index(0), Some(1));
    assert_eq!(saved.clip_id_from_disk_index(1), Some(2));
    history.replay(&mut saved, false).unwrap();
    let mut undone = saved.save_rebased(&target).unwrap();
    assert_eq!(undone.nodes.len(), initial_nodes);
    assert_eq!(undone.clips.len(), 1);
    assert_eq!(undone.clip_id_from_disk_index(0), Some(1));
    history.replay(&mut undone, true).unwrap();
    let restored = undone.save_rebased(&target).unwrap();
    assert_eq!(restored.nodes.len(), initial_nodes + 2);
    assert_eq!(restored.clip_id_from_disk_index(0), Some(1));
    assert_eq!(restored.clip_id_from_disk_index(1), Some(2));
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(weapon.clips[0].channels[0].sample(1.0), [7.0, 8.0, 9.0]);
    fs::rename(&source, dir.0.join("武器.移开")).unwrap();

    // 只交给子进程磁盘目录。显式检查回执，防止测试改名后 --exact 运行零项仍返回成功。
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", "copied_animation_reopens_without_source", "--nocapture"])
        .env(REOPEN_ROOT, &dir.0)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && stdout.contains(REOPENED),
        "独立重开失败\n{stdout}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
