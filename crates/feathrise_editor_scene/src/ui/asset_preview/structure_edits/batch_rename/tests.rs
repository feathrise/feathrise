//! 从公共内容树冻结批量改名选区，并核对预检、修正和再次确认的状态切换。

mod queue;
mod preview;

use super::{BatchRename, EditorLocale, GlbTreeSelection, RenameSelection, RenameStage};
use feathrise_editor_animation_model::data::tests::{test_document, test_scene};
use feathrise_editor_scene_model::tree::{MAX_GLTF_ENTRY_ROWS_PER_FRAME, asset::{Source, TreeModifiers, TreeState}, content::Tree};
use std::{path::Path, sync::Arc};
use feathrise_editor_animation_model::data::{ContentItem, ContentKind, ContentRename, GlbResourceId};
use feathrise_editor_scene_model::tree::content::{Index, Kind, Row, from_json};
use std::sync::atomic::AtomicBool;

fn node(id: usize) -> ContentItem {
    ContentItem { kind: ContentKind::Node, id }
}

#[test]
fn repeated_scene_references_are_one_item_but_distinct_equal_names_stay_selected() {
    let active = AtomicBool::new(false);
    // Scene0 的两个关节实例共用同一网格。Scene1 再次引用关节 7，不能引入第三个身份。
    let mut json = serde_json::json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[7,2]}, {"nodes":[7]}],
        "nodes":vec![serde_json::json!({});8], "materials":vec![serde_json::json!({});8],
        "meshes":[{"primitives":[{"attributes":{}, "material":7}]}], "skins":[{"joints":[7,2]}],
    });
    for id in [2usize, 7] { json["nodes"][id] = serde_json::json!({"name":"同名", "mesh":0}); }
    let doc = test_scene(&json);
    let tree = Arc::new(from_json(&json, None, &active).unwrap());
    let material = |index| tree.resource_row(GlbResourceId { kind: "materials", index }).unwrap();
    assert_eq!(tree.scene_zero(), 0..7);
    assert_eq!(tree.get(8).unwrap().content_item(), Some(node(7)));
    let source = Source::new(Path::new(""), "humanoid.glb", 1, Some(&tree));
    let mut pick = GlbTreeSelection::default();
    let mut state = TreeState { selected: Some(source.clone()),
        complete: Some((source, Ok(Tree::new(tree.clone(), &active).unwrap()))), ..Default::default() };
    let mut resolve = |ids: &[usize], nodes_only, cancel: &AtomicBool| {
        pick.select(doc.source_path().to_owned(), Some(node(7)), false, false, false);
        state.selected_rows = Arc::new(ids.to_vec());
        state.project_rows(&mut pick, nodes_only);
        RenameSelection::freeze(&pick, &doc, tree.clone(), state.selected_rows.clone())?
            .resolve(&doc, cancel, EditorLocale::Chinese)
    };
    let ids = [1, 4, 8, material(7)];
    assert_eq!(resolve(&ids, false, &active).unwrap(),
        [node(2), node(7), ContentItem { kind: ContentKind::Material, id: 7 }]);
    // 视口的网格和图元归所属节点。直接在树里混选同样的行时则整批拒绝。
    assert_eq!(resolve(&[1, 2, 3, 4], true, &active).unwrap(), [node(2), node(7)]);
    for unsupported in [0, 2, 3, material(0) - 1, tree.len()] {
        assert!(resolve(&[1, unsupported], false, &active).is_err(), "row {unsupported}");
    }
    assert!(resolve(&ids, false, &AtomicBool::new(true)).is_err());
    // 原选区只有网格行，精简树上的两个所属节点仍与右键入口共用同一高亮判定。
    let hits = [7, 2].map(|id| tree.viewport_node_row(id, false).unwrap());
    assert_eq!(hits, [2, 5]);
    assert_eq!(resolve(&hits, true, &active).unwrap(), [node(2), node(7)]);
    state.result_mut().unwrap().as_mut().unwrap().set_compact(true);
    let compact = state.result().unwrap().as_ref().unwrap();
    for (hit, owner) in [(2, 1), (5, 4)] {
        assert!(compact.visible_position(hit).is_none() && compact.visible_position(owner).is_some());
        assert!(!state.selected_rows.contains(&owner));
        assert!(state.row_selected(owner, tree.get(owner).unwrap(), &pick, doc.source_path()));
    }
}

fn finish_projection(state: &mut TreeState, pick: &mut GlbTreeSelection) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while pick.projecting {
        state.poll_rows(pick);
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn following_the_last_viewport_row_preserves_only_the_completed_projection() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    let count = MAX_GLTF_ENTRY_ROWS_PER_FRAME + 1;
    let json = serde_json::json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":(0..count).collect::<Vec<_>>()}],
        "nodes":vec![serde_json::json!({});count],
    });
    let doc = test_scene(&json);
    let active = AtomicBool::new(false);
    let index = Arc::new(from_json(&json, None, &active).unwrap());
    let source = Source::new(Path::new(""), "humanoid.glb", 1, Some(&index));
    let mut state = TreeState {
        selected: Some(source.clone()), complete: Some((source, Ok(Tree::new(index.clone(), &active).unwrap()))),
        selected_row: Some(count), selected_rows: Arc::new((1..=count).collect()), ..Default::default()
    };
    let mut pick = GlbTreeSelection::default();
    let path = doc.source_path().to_owned();
    pick.select(path.clone(), Some(node(count - 1)), false, false, false);
    let freeze = |pick: &GlbTreeSelection, state: &TreeState| {
        RenameSelection::freeze(pick, &doc, index.clone(), state.selected_rows.clone())
    };
    state.project_rows(&mut pick, true);
    assert!(pick.projecting && freeze(&pick, &state).is_err());
    assert!(state.reveal_raw(state.revision, count).is_some());
    finish_projection(&mut state, &mut pick);
    let items = freeze(&pick, &state).unwrap().resolve(&doc, &active, EditorLocale::Chinese).unwrap();
    assert_eq!(items, (0..count).map(node).collect::<Vec<_>>());
    // 换代时原树只复核主项的属性，不能把其余旧区间当成新一轮多选。
    index.refresh_properties(Some(count), &mut pick);
    assert!(pick.properties.is_some() && freeze(&pick, &state).is_err());
    // 清理或撤销后，仍留在原目录上的高亮行不再授权改名。
    pick.select(path, None, false, false, false);
    assert!(freeze(&pick, &state).is_err());
}

#[test]
fn select_all_keeps_a_current_mixed_projection_but_never_revives_it_after_reload() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    let active = AtomicBool::new(false);
    let doc = Arc::new(test_document());
    let path = doc.source_path();
    let json = doc.source_structure().json();
    let index = Arc::new(from_json(json, Some(&doc), &active).unwrap());
    let primary = index.node_row(0).unwrap();
    let clip = ContentItem { kind: ContentKind::Animation, id: 1 };
    for reload in [false, true] {
        let source = Source::new(Path::new(""), path.to_str().unwrap(), 1, Some(&index));
        let tree = Tree::new(index.clone(), &active).unwrap();
        let visible = tree.visible_position(primary).unwrap();
        let mut state = TreeState { selected: Some(source.clone()),
            complete: Some((source, Ok(tree))), ..Default::default() };
        let mut pick = GlbTreeSelection::default();
        state.select_rows(1, 1, Default::default());
        pick.select(path.to_owned(), Some(clip), false, false, false);
        state.select_rows(primary, visible, TreeModifiers { toggle: true, range: false });
        pick.select(path.to_owned(), Some(node(0)), true, false, false);
        pick.properties = index.properties(primary);
        state.project_rows(&mut pick, false);
        let resolve = |index| RenameSelection::freeze(&pick, &doc, index, state.selected_rows.clone())?
            .resolve(&doc, &active, EditorLocale::Chinese);
        assert_eq!(resolve(index.clone()).unwrap(), [clip, node(0)]);
        // 同号的磁盘动画行不能冒认已发布的草稿片段。
        assert!(resolve(Arc::new(from_json(json, None, &active).unwrap())).is_err());
        if reload {
            // 新目录仍能复核主节点，旧动画号却已改名。Ctrl+A 不可重新授权其余旧类别。
            let mut next = (*doc).clone();
            next.clips[1].name = "替换片段".into();
            let next = Arc::new(next);
            let refreshed = from_json(json, Some(&next), &active).unwrap();
            let retained = refreshed.reloaded_row(&index, state.selected_row, pick.item);
            assert_eq!(retained, Some(primary));
            refreshed.refresh_properties(retained, &mut pick);
            assert!(pick.properties.is_some() && pick.contains(path, clip));
            pick.all_in_document(&next, ContentKind::Node);
            assert!(!pick.projecting && !pick.explicit_all && pick.frozen_spans(path).is_empty());
        } else {
            pick.all_in_document(&doc, ContentKind::Node);
            finish_projection(&mut state, &mut pick);
            let selected = RenameSelection::freeze(&pick, &doc, index.clone(), state.selected_rows.clone()).unwrap();
            assert_eq!(selected.resolve(&doc, &active, EditorLocale::Chinese).unwrap(), [clip, node(0), node(1)]);
        }
    }
}

#[test]
fn explicit_select_all_supersedes_old_rows_and_keeps_sparse_clip_identity() {
    use feathrise_editor_animation_model::resources::Edit;

    let mut doc = test_document();
    for position in 2..5 {
        let snapshot = doc.duplicate_clip(0).unwrap();
        Edit::ClipSlot { position, snapshot, insert_forward: true }.apply(&mut doc, true).unwrap();
    }
    let removed = doc.snapshot_clip(1).unwrap();
    Edit::ClipSlot { position: 1, snapshot: removed, insert_forward: false }.apply(&mut doc, true).unwrap();
    doc.clips.reverse();
    let doc = Arc::new(doc);
    let clip = |id| ContentItem { kind:ContentKind::Animation, id };
    let mut pick = GlbTreeSelection::default();
    let path = doc.source_path().to_owned();
    pick.select(path.clone(), Some(clip(3)), false, false, false);
    pick.all_in_document(&doc, ContentKind::Animation);
    let active = AtomicBool::new(false);
    // 旧可见选区指向两个节点。全选覆盖了折叠部分，不能沿用这两行，也不能按位置冒认空洞编号。
    let old = Arc::new(Index::new((0..2).map(|index| Row {
        kind: Kind::Node, index, name: format!("旧行{index}"), depth: 0,
    }).collect(), &active).unwrap());
    let resolve = |pick: &GlbTreeSelection, cancel: &AtomicBool| {
        RenameSelection::freeze(pick, &doc, old.clone(), Arc::new(vec![0, 1]))?
            .resolve(&doc, cancel, EditorLocale::Chinese)
    };
    assert_eq!(resolve(&pick, &active).unwrap(), [clip(0), clip(2), clip(3), clip(4)]);
    // 原文档仍有人持有，新文档有相同路径和编号，也不能重用之前的全选。
    let replaced = (*doc).clone();
    assert!(RenameSelection::freeze(&pick, &replaced, old.clone(), Arc::new(vec![0, 1])).is_err());
    assert!(resolve(&pick, &AtomicBool::new(true)).is_err());
    // 减掉 0 和 2 时，历史缺口 1 不能单独保留为一段选区。
    pick.select(path.clone(), Some(clip(0)), true, false, false);
    assert_eq!(resolve(&pick, &active).unwrap(), [clip(2), clip(3), clip(4)]);
    pick.select(path, Some(clip(2)), true, false, false);
    assert_eq!(resolve(&pick, &active).unwrap(), [clip(3), clip(4)]);
    pick.begin_visible();
    assert!(resolve(&pick, &active).is_err());
}

#[test]
fn only_the_latest_checked_nonempty_change_can_be_confirmed() {
    let mut batch = BatchRename { ticket: 12, stage: RenameStage::Editing, ..Default::default() };
    let row = |name: &str, reason: Option<&str>| ContentRename {
        item: node(7), old_name: "原名".into(), new_name: name.into(), conflict: reason.map(str::to_owned),
    };
    batch.adopt_preview(vec![row("原名", None)], false, None);
    assert_eq!(batch.stage(), RenameStage::Editing);
    batch.adopt_preview(vec![row("重名", Some("冲突"))], true, Some(0));
    assert_eq!(batch.stage(), RenameStage::Editing);
    assert_eq!(batch.first_conflict(), Some(0));
    assert_eq!(batch.row(0).unwrap().conflict.as_deref(), Some("冲突"));
    let revision = batch.revision();
    batch.edit(0, "可用".into());
    assert!(!batch.checked());
    assert_eq!(batch.first_conflict(), None);
    assert_ne!(batch.revision(), revision);
    batch.adopt_preview(vec![row("可用", None)], true, None);
    assert_eq!(batch.stage(), RenameStage::Ready);
    batch.edit(0, "再次修改".into());
    assert_eq!(batch.ticket(), 12);
    assert_eq!(batch.stage(), RenameStage::Editing);
    assert!(!batch.checked());
    assert_eq!(batch.row(0).unwrap().new_name, "再次修改");
}
