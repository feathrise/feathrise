//! 首次进入和取消必须能启动、回收公共网格资产监听，不依赖其他场景预先占用监听。

use super::*;
use bevy::asset::AssetPlugin;

#[test]
fn first_transition_waits_for_flush_then_watches_and_retires() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Mesh>();
    super::super::mesh_asset_versions::install(&mut app);
    let (source, candidate) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        (meshes.add(Cuboid::default()), meshes.add(Cuboid::default()))
    };
    app.update(); // 没有监听时也须完成真实 AssetEventSystems 收口。
    let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
    assert!(app.world().resource::<MeshAssetVersions>().caught_up(tick));

    let mut cancelled = InstanceTransition::new(0, Entity::PLACEHOLDER);
    assert!(cancelled.watch_primitive(app.world_mut(), source.id(), candidate.id(), candidate.id(), None).unwrap());
    assert_eq!(cancelled.watched.len(), 3, "收口后必须一次登记三份包括别名在内的引用");
    assert!(cancelled.assets_ready(app.world()).unwrap());
    assert!(!cancelled.retire_assets(app.world_mut(), 2));
    assert!(cancelled.retire_assets(app.world_mut(), 1), "取消须按引用数释放包括别名在内的全部监听");

    let mut transition = InstanceTransition::new(0, Entity::PLACEHOLDER);
    app.world_mut().increment_change_tick();
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[2.0, 0.0, 0.0]; 24]);
    assert!(!transition.watch_primitive(app.world_mut(), source.id(), candidate.id(), candidate.id(), None).unwrap());
    assert!(transition.watched.is_empty(), "未收口时不得先冻结旧来源票据");
    app.update(); // 从 AssetEventSystems 收口登记前的真实写入。
    assert!(transition.watch_primitive(app.world_mut(), source.id(), candidate.id(), candidate.id(), None).unwrap());
    assert!(transition.assets_ready(app.world()).unwrap());
    assert_eq!(transition.watched.len(), 3, "等待重试不能重复登记别名");
    app.world_mut().increment_change_tick();
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
    assert!(!transition.assets_ready(app.world()).unwrap());
    app.update();
    assert!(transition.assets_ready(app.world()).is_err(), "实际来源修改必须撤销收口后的旧票据");
    assert!(transition.retire_assets(app.world_mut(), 3));
}
