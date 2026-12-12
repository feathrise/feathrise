//! 真实 Mesh 在首次登记和事件收口之间修改时，旧历史候选不能获得新的来源信用。

use super::*;

fn setup() -> (App, MeshCandidateAsset, Handle<Mesh>, Handle<Mesh>, NodeSurfaces, Entity) {
    let (mut app, asset, candidate) = super::super::test_glb::loaded();
    app.world_mut().increment_change_tick();
    let source = {
        let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
        let original = assets.get(&candidate).unwrap().clone();
        assets.add(original) // Added 会在第一次 watch 后才由真实资产系统发布。
    };
    let world = app.world_mut();
    let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    let primitive = world.spawn((Mesh3d(source.clone()), MeshMaterial3d::<StandardMaterial>::default(),
        Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
    let mut base = NodeSurfaces::begin_direct(world, node, primitive, 0).unwrap();
    while !base.wrap_step(world).unwrap() {}
    (app, asset, source, candidate, base, node)
}

#[test]
fn old_added_event_can_settle_before_initial_history_proof() {
    let (mut app, asset, _, _, base, node) = setup();
    let bounds = [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))];
    let mut transition = InstanceTransition::new(0, node);
    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(!transition.ready());
    assert!(transition.watched.is_empty());
    app.update(); // 已存在来源的 Added 从 Bevy 实际队列迟到，并无后续修改。
    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(transition.ready(), "正常加载后的旧 Added 不应永久阻止历史编辑");
    assert!(transition.retire_assets(app.world_mut(), 3));
}

#[test]
fn modification_queued_before_first_watch_can_settle_without_false_conflict() {
    let (mut app, asset, source, _, base, node) = setup();
    let positions = match app.world().resource::<Assets<Mesh>>().get(&source).unwrap()
        .attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
        bevy::mesh::VertexAttributeValues::Float32x3(values) => values.clone(),
        _ => panic!("夹具缺少顶点位置"),
    };
    // 实际发出 Modified，但内容仍与候选相同，且此次写入发生在监听登记之前。
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    let bounds = [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))];
    let mut transition = InstanceTransition::new(0, node);
    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(!transition.ready());
    app.update();
    transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
    assert!(transition.ready(), "登记前已排队的无内容变化 Modified 不应被误判成迟到写入");
    assert!(transition.retire_assets(app.world_mut(), 3));
}

#[test]
fn modified_mesh_between_first_watch_and_flush_cannot_adopt_old_history() {
    for change_candidate in [false, true] {
        let (mut app, asset, source, candidate, base, node) = setup();
        let bounds = [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))];
        let mut transition = InstanceTransition::new(0, node);
        transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
        assert!(!transition.ready());
        assert!(transition.watched.is_empty());
        app.update(); // 先清除登记前的真实 Added，之后同一独占操作冻结监听和版本。
        transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).unwrap();
        assert!(transition.ready());
        assert_eq!(transition.watched.len(), 3);
        let changed = if change_candidate { &candidate } else { &source };
        app.world_mut().increment_change_tick();
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(changed).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 4]);
        assert!(!transition.assets_ready(app.world()).unwrap());
        assert!(transition.reveal(app.world_mut(), base.group).is_err(), "迟写尚未收口时不能显示候选");
        app.update(); // 冲刷登记后的真实 Modified。
        assert!(transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, COMPARISON_BYTES_PER_FRAME).is_err(),
            "{}真实改写后不能用旧作者候选重新授信", if change_candidate { "候选" } else { "来源" });
        assert_eq!(transition.conflicted(), !change_candidate, "只有实际原网格改写才标记来源冲突");
        assert_eq!(app.world().get::<Visibility>(base.group), Some(&Visibility::Inherited));
        assert!(transition.retire_assets(app.world_mut(), 3));
        let meshes = app.world().resource::<Assets<Mesh>>();
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
            meshes.get(changed).unwrap().attribute(Mesh::ATTRIBUTE_POSITION)
        else { panic!("真实修改的网格已失效") };
        assert_eq!(positions[0], [3.0, 0.0, 0.0], "取消必须保留外部修改");
    }
}

#[test]
fn real_source_changes_during_budgeted_history_comparison_cannot_publish() {
    for replace_component in [false, true] {
        let (mut app, asset, source, _, base, node) = setup();
        let bounds = [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))];
        let primitive = *base.originals.get(&0).unwrap();
        let mut transition = InstanceTransition::new(0, node);
        app.update(); // 正式资产系统先收口 setup 中的 Added。
        transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, 4).unwrap();
        assert!(!transition.ready());
        assert!(transition.comparison.is_some(), "四字节预算应保留真实在途比较");
        assert_eq!(transition.watched.len(), 3, "同资产别名不能重复增加基线监听");

        app.world_mut().increment_change_tick();
        let replacement = if replace_component {
            let mesh = app.world().resource::<Assets<Mesh>>().get(&source).unwrap().clone();
            let replacement = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
            app.world_mut().entity_mut(primitive).insert(Mesh3d(replacement.clone()));
            Some(replacement)
        } else {
            let mut positions = match app.world().resource::<Assets<Mesh>>().get(&source).unwrap()
                .attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
                bevy::mesh::VertexAttributeValues::Float32x3(values) => values.clone(),
                _ => panic!("夹具缺少顶点位置"),
            };
            positions[0][0] += 7.0;
            app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
                .insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            None
        };
        app.update(); // 真实 Modified 或无关 Added 分别经过资产收口。
        assert!(transition.prepare(app.world_mut(), &base, &asset, &asset, None, &bounds, false, 128, 4).is_err());
        assert!(transition.conflicted());
        assert_eq!(app.world().get::<Visibility>(base.group), Some(&Visibility::Inherited));
        if let Some(replacement) = replacement {
            assert_eq!(app.world().get::<Mesh3d>(primitive).unwrap().0, replacement,
                "组件被接管后不能覆盖新的网格句柄");
        }
        assert!(transition.retire_assets(app.world_mut(), 3));
    }
}
