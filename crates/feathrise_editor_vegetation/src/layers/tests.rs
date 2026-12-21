//! 植被作者图层结构操作的纯值回归。
use super::{*, fixtures::{authoring, output}};
use feathrise_scene_content::SceneVegetationAuthorGroupMode;

#[test]
fn duplicate_uses_copy_on_write_and_new_group_moves_only_the_selected_layer() {
    let mut authoring = authoring();
    let base = Arc::new(vec![0, 64, 128, 255]);
    let mut densities = BTreeMap::from([("base-grass".to_owned(), base.clone())]);
    let duplicated = mutate_authoring(
        EditorAction::VegetationDuplicateLayer,
        Some(0),
        "scenes/test",
        &mut authoring,
        &mut densities,
    )
    .expect("复制作者图层应成功");
    assert_eq!(duplicated.selected, Some(1));
    let duplicate_id = authoring.layers[1].id.clone();
    assert!(Arc::ptr_eq(&base, &densities[&duplicate_id])); // 点击复制不在主线程复制整张R8。

    mutate_authoring(
        EditorAction::VegetationNewGroup,
        Some(1),
        "scenes/test",
        &mut authoring,
        &mut densities,
    )
    .expect("新组应接入选中副本");
    assert_eq!(authoring.groups.len(), 2);
    assert_eq!(authoring.layers[0].group_id, "base");
    assert_eq!(authoring.layers[1].group_id, authoring.groups[1].id);
    mutate_authoring(
        EditorAction::VegetationCycleGroupMode,
        Some(1),
        "scenes/test",
        &mut authoring,
        &mut densities,
    )
    .expect("选中组应能独立切换规则");
    assert_eq!(
        authoring.groups[1].mode,
        SceneVegetationAuthorGroupMode::WeightedPartition
    );
}

#[test]
fn locked_layer_rejects_destructive_structure_changes() {
    let mut authoring = authoring();
    authoring.layers[0].locked = true;
    let mut densities = BTreeMap::from([("base-grass".to_owned(), Arc::new(vec![0; 4]))]);
    assert!(
        mutate_authoring(
            EditorAction::VegetationDeleteSelected,
            Some(0),
            "scenes/test",
            &mut authoring,
            &mut densities,
        )
        .is_err()
    );
    assert_eq!(authoring.layers.len(), 1); // 失败局部变换没有删除锁定层。
}

#[test]
fn deleting_the_last_unlocked_layer_leaves_a_valid_empty_author_list() {
    let mut authoring = authoring();
    let mut densities = BTreeMap::from([("base-grass".to_owned(), Arc::new(vec![0; 4]))]);

    let deleted = mutate_authoring(
        EditorAction::VegetationDeleteSelected,
        Some(0),
        "scenes/test",
        &mut authoring,
        &mut densities,
    )
    .expect("最后一层未锁定时应允许删除到零层");

    assert_eq!(deleted.selected, None); // 零层状态不伪造第零层选择。
    assert!(authoring.layers.is_empty()); // 作者列表真实为空。
    assert!(densities.is_empty()); // 对应R8内存表同步移除且未破坏磁盘文件。
}

#[test]
fn empty_author_list_can_create_the_explicitly_selected_wheat_layer() {
    let grass = output();
    let mut wheat = grass.clone();
    wheat.id = "wheat".to_owned();
    wheat.label = "麦田".to_owned();
    wheat.runtime_profile = Some("hn01_wheat".to_owned());
    let outputs = vec![grass, wheat];
    let mut authoring = authoring();
    authoring.layers.clear(); // 复现用户删除全部作者图层后的真实空列表状态。
    let mut densities = BTreeMap::new();

    let created = add_layer_with_canvas(
        None, Some("wheat"), "scenes/test", &outputs,
        &mut authoring,
        &mut densities, NewLayerCanvas::Blank(vec![0; 4]),
    )
    .expect("空作者列表应能按已选正式输出新建麦田层");

    assert_eq!(created.selected, Some(0));
    assert_eq!(authoring.layers.len(), 1);
    assert_eq!(authoring.layers[0].output_layer_id, "wheat");
    assert!(authoring.layers[0].label.starts_with("麦田"));
    assert_eq!(densities[&authoring.layers[0].id].as_slice(), &[0; 4]);
}
