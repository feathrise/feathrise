//! 空气墙高度字段的目标身份与回滚回归。

use super::*; // 测试可访问父模块私有稳定目标和写入函数。

#[test]
fn vertical_fields_share_validation_without_touching_other_fields() {
    let map = SceneId::parse("MAP-wall-height").unwrap(); // 独立测试墙。
    let mut document =
        SceneBoundariesAsset::rectangular_default(&map, [-20.0; 2], [20.0; 2], 0.0, 20.0).unwrap();
    let path = &mut document.paths[0];
    let original = path.clone();
    assert!(set_field(path, BoundaryField::Bottom, original.top_y).is_err()); // 禁止零高或负高。
    assert_eq!(*path, original); // 错误原子保持原值。
    assert!(set_field(path, BoundaryField::Top, f32::NAN).is_err());
    assert!(set_field(path, BoundaryField::Bottom, 1.0).unwrap());
    assert!(set_field(path, BoundaryField::Top, 4.0).unwrap());
    assert_eq!(path.points, original.points); // 不修改几何或创建额外点。
}

#[test]
fn editing_wall_height_keeps_the_same_mesh_topology() {
    let map = SceneId::parse("MAP-mesh-height").unwrap();
    let mut doc = SceneBoundariesAsset::rectangular_default(&map, [-20.0; 2], [20.0; 2], -2.0, 20.0).unwrap();
    let path = &mut doc.paths[0];
    let source = path.editable_surface().unwrap();
    let bottom = path.bottom_y;
    path.surface = Some(source.clone());
    assert!(set_field(path, BoundaryField::Top, 38.0).unwrap());
    let body = path.surface.as_ref().unwrap();
    assert!(body.geometry.same_storage(&source.geometry));
    let [min, max] = body.bounds();
    assert!((min.y - bottom).abs() < 0.0005);
    assert!((max.y - 38.0).abs() < 0.0005);
}

#[test]
fn scalar_rollback_preserves_external_geometry_and_other_fields() {
    let mut draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    let document =
        SceneBoundariesAsset::rectangular_default(&draft.scene_id, [0.0; 2], [10.0; 2], 0.0, 20.0)
            .unwrap();
    let before = document.paths[0].clone();
    let target = BoundaryThicknessTarget {
        scene_id: draft.scene_id.clone(),
        path_id: before.id.clone(),
        authoring_revision: 0,
    };
    draft.boundaries = Some(document);
    let mut session = EditorAuthoringSession {
        draft: Some(draft),
        ..default()
    };
    let scrub = BoundaryScrub {
        entity: Entity::PLACEHOLDER,
        target,
        index: 0,
        field: BoundaryField::Top,
        before: before.clone(),
        latest: 80.0,
        latest_surface: None,
        aborted: false,
    };
    let path = &mut session
        .draft
        .as_mut()
        .unwrap()
        .boundaries
        .as_mut()
        .unwrap()
        .paths[0];
    path.top_y = 80.0; // 当前事务拥有的临时值。
    path.visible = false; // 其他事务修改独立字段。
    rollback(&mut session, &scrub);
    let path = &mut session
        .draft
        .as_mut()
        .unwrap()
        .boundaries
        .as_mut()
        .unwrap()
        .paths[0];
    assert_eq!(path.top_y, before.top_y); // 恢复本字段。
    assert!(!path.visible); // 保留外部字段。
    path.top_y = 90.0; // 外部修改同字段后失去回滚所有权。
    rollback(&mut session, &scrub);
    assert_eq!(
        session
            .draft
            .as_ref()
            .unwrap()
            .boundaries
            .as_ref()
            .unwrap()
            .paths[0]
            .top_y,
        90.0
    );
}

#[test]
fn viewport_selected_secondary_path_is_the_numeric_target() {
    let mut draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    let mut document =
        SceneBoundariesAsset::rectangular_default(&draft.scene_id, [0.0, 0.0], [10.0, 10.0], 0.0, 20.0)
            .unwrap();
    document.paths.push(document.paths[0].clone());
    document.paths[1].id = "inner".into();
    draft.boundaries = Some(document);
    let map = draft.scene_id.clone();
    let mut session = EditorAuthoringSession {
        draft: Some(draft),
        selected_boundary_path: Some((map, "inner".into())),
        ..default()
    };
    let target = selected_target(&session).unwrap(); // 高度控件通过生产解析器获取次路径。
    assert_eq!(target.path_id, "inner");
    let document = session.draft.as_mut().unwrap().boundaries.as_mut().unwrap();
    let first = document.paths[0].clone();
    assert!(set_target_value(document, &target, 4.0).unwrap());
    assert_eq!(document.paths[0], first); // 没有误写首路径。
    assert_eq!(document.paths[1].top_y, 4.0);
}

#[test]
fn height_write_uses_stable_path_id_after_reorder() {
    let scene_id = SceneId::parse("MAP-boundary-numeric").expect("测试场景ID合法"); // 构造正式稳定身份。
    let mut document = SceneBoundariesAsset::rectangular_default(
        &scene_id,        // 边界所属场景。
        [-50.0, -50.0], // 合法世界最小角。
        [50.0, 50.0],   // 合法世界最大角。
        -20.0,          // 合法墙底。
        40.0,           // 合法墙高跨度。
    )
    .expect("默认边界应可构造");
    let target = BoundaryThicknessTarget {
        scene_id,                                // 冻结测试场景。
        path_id: document.paths[0].id.clone(), // 冻结稳定路径ID。
        authoring_revision: 0,                 // 纯函数不读取修订。
    };
    document.paths.insert(0, document.paths[0].clone()); // 模拟数组前插并改成其他路径身份。
    document.paths[0].id = "other".to_owned(); // 旧下标现在指向其他路径。
    let first = document.paths[0].clone();
    assert!(set_target_value(&mut document, &target, 3.5).expect("稳定目标仍存在")); // 写入必须按ID寻找原路径。
    assert_eq!(document.paths[0], first); // 新首项不得被旧下标误写。
    assert_eq!(document.paths[1].top_y, 3.5); // 原稳定路径收到新顶部高度。
}
